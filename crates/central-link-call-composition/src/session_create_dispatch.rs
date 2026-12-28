//! Central authorization and `CallMac(CreateSession)` dispatch for both signed-in Owners
//! (Person WS) and authenticated live Parent sessions (Machine Link).
//!
//! Neither entry point holds a SQL transaction or Central's organization turn while awaiting
//! `CallMac(CreateSession)`, allowing the target Mac's `RegisterFleetSession` callback to
//! enter Central, atomically consume the single-use grant, and commit cleanly.

use super::OrganizationLinkDispatcher;
use crate::{
    OrganizationSessionTransactions, SessionApplyFailure, SessionApplyFault,
    apply_failure::SessionApplySuccess,
};
use central_engine_model::{Context, EngineTime};
use central_link_protocol::{
    CentralCallReply, CentralLinkRpc, LinkCallRefusal, TypedCallResult,
    session_create_rpc::{
        CreateRemoteSessionRefusal, CreateRemoteSessionReply, CreateRemoteSessionRequest,
        CreateSessionRpc, CreateSessionTarget, ExecuteCreateSession, ExecuteCreateSessionReply,
        RemoteCreateCreator, is_forbidden_remote_mode,
    },
};
use central_storage::StoreFailure;
use collaboration_central_core::{
    CentralCallWork, PersonCreateSessionOutcome, PersonCreatedSession, RemoteCreateTransportError,
    ValidatedMachineConnection, recheck_lent_link_authority,
};
use fleet_actor_identity::{
    AuthenticatedRemoteCreateParent, CentralCreateGrantAuthority,
    DEFAULT_REMOTE_CREATE_GRANT_TTL_MS, GrantedSessionKind, OwnerCreateCaller, OwnerCreateWitness,
    PendingCreateGrantBinding, RemoteCreateAuthorizationRefusal, SessionService,
};
use fleet_identity_protocol::{
    EnrollmentId, OrganizationId, PresentedSessionSecret, SessionCreateGrant,
};
use fleet_lent_transaction::CentralTransaction;
use fleet_rpc::Envelope;
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, types::Type,
};
use std::{
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex},
};
use workspace_ids::WorkspaceId;
use zeroize::Zeroizing;

enum CreateCallerKind {
    MacSession { target_machine_label: String },
    PersonOwner,
}

impl CreateCallerKind {
    fn requires_update(&self) -> CreateRemoteSessionRefusal {
        match self {
            Self::PersonOwner => CreateRemoteSessionRefusal::UnsupportedProgram {},
            Self::MacSession {
                target_machine_label,
            } => CreateRemoteSessionRefusal::MachineRequiresUpdate {
                machine_label: target_machine_label.clone(),
            },
        }
    }

    fn refusal(&self, error: RemoteCreateTransportError) -> CreateRemoteSessionRefusal {
        match error {
            RemoteCreateTransportError::TargetRequiresUpdate => self.requires_update(),
            RemoteCreateTransportError::MachineOffline => {
                CreateRemoteSessionRefusal::MachineOffline {}
            }
            RemoteCreateTransportError::MachineDoesNotHandleCreate => {
                CreateRemoteSessionRefusal::MachineDoesNotHandleCreate {}
            }
            RemoteCreateTransportError::CallFailed(message) => {
                CreateRemoteSessionRefusal::execution_failed(message)
            }
        }
    }
}

enum ParentPrecheckOutcome {
    Authorized {
        parent: AuthenticatedRemoteCreateParent,
        now: EngineTime,
    },
    Refused(CreateRemoteSessionRefusal),
}

enum OwnerPrecheckOutcome {
    Authorized {
        witness: OwnerCreateWitness,
        enrollment_id: EnrollmentId,
        now: EngineTime,
    },
    /// The Owner is no longer an active member with `UseMachines`.
    NotPermitted,
    Refused(CreateRemoteSessionRefusal),
}

impl<Transactions, Approvals, Db> OrganizationLinkDispatcher<Transactions, Approvals>
where
    Transactions: OrganizationSessionTransactions,
    Approvals: Send + Sync,
    for<'loan> Transactions::Transaction<'loan>: CentralTransaction<Database = Db>,
    Db: Database,
    Db::Arguments: IntoArguments<Db>,
    String: Type<Db> + for<'query> Encode<'query, Db> + for<'row> Decode<'row, Db>,
    Option<String>: Type<Db> + for<'query> Encode<'query, Db> + for<'row> Decode<'row, Db>,
    Option<i64>: Type<Db> + for<'query> Encode<'query, Db> + for<'row> Decode<'row, Db>,
    i64: Type<Db> + for<'query> Encode<'query, Db> + for<'row> Decode<'row, Db>,
    for<'row> &'row str: ColumnIndex<Db::Row>,
{
    pub(super) fn dispatch_machine_create_session<'call>(
        &'call self,
        machine: &'call ValidatedMachineConnection,
        envelope: Envelope<OrganizationId, CreateRemoteSessionRequest>,
    ) -> Pin<Box<dyn Future<Output = Result<CentralCallWork, StoreFailure>> + Send + 'call>> {
        Box::pin(async move {
            if &envelope.target != machine.organization_id() {
                return Ok(TypedCallResult::Refused {
                    reason: LinkCallRefusal::WrongTarget,
                }
                .into());
            }
            let target_org = envelope.target;
            let request = envelope.body;
            let answer_reply = |body: CreateRemoteSessionReply| -> CentralCallWork {
                TypedCallResult::Answered {
                    reply: CreateSessionRpc::reply(Envelope {
                        target: target_org.clone(),
                        body,
                    }),
                }
                .into()
            };

            // Temporary rule (Owner, 2 Nov 2026, sessions/R49): for now, any proven live ordinary
            // session may create an ordinary session in its own workspace on any enrolled machine
            // allowed in that workspace without an approval step. Do not assume this policy is permanent.
            let requested_kind = if request.delegate {
                GrantedSessionKind::Delegate
            } else {
                GrantedSessionKind::Ordinary
            };
            let Some(proof) = request.caller_session.clone() else {
                return Ok(answer_reply(CreateRemoteSessionReply::Refused {
                    reason: CreateRemoteSessionRefusal::AuthenticationRequired {},
                }));
            };
            if is_forbidden_remote_mode(&request.mode) {
                return Ok(answer_reply(CreateRemoteSessionReply::Refused {
                    reason: CreateRemoteSessionRefusal::FullAccessForbidden {},
                }));
            }

            // Step 1: Short SQL transaction to verify link authority, authenticate the Parent,
            // confirm its secret if unconfirmed, check target workspace + collaboration, and
            // capture the Parent's exact authenticating attachment for Lane 3 old-host fencing.
            let precheck_slot: Arc<Mutex<Option<ParentPrecheckOutcome>>> =
                Arc::new(Mutex::new(None));
            let slot_writer = Arc::clone(&precheck_slot);
            let machine_cloned = machine.clone();
            let inputs = self.inputs.clone();
            let target_machine_id = request.target_machine_id.clone();
            let requested_workspace = request.workspace_id.clone();
            let org_for_reply = target_org.clone();
            let tx_result = self
                .transactions
                .apply(target_org.clone(), move |loan| {
                    Box::pin(async move {
                        let (time, lapse) = recheck_lent_link_authority(
                            loan,
                            machine_cloned.attachment_ref(),
                            inputs.clock.as_ref(),
                        )
                        .await?;
                        if let Some(cause) = lapse {
                            return Ok(SessionApplySuccess::AuthorityLapsed(cause));
                        }
                        let now = EngineTime::from_timestamp_millis(time.unix_millis()).ok_or(
                            SessionApplyFailure::Terminal(
                                SessionApplyFault::ApplyingClockOutOfRange,
                            ),
                        )?;
                        let mut ids = super::ApplyingIds(inputs.ids.as_ref());
                        let mut context = Context { now, ids: &mut ids };
                        let presented = PresentedSessionSecret::Secret {
                            secret: proof.secret,
                        };
                        let outcome = SessionService::in_transaction(loan)
                            .authorize_parent_remote_create(
                                &machine_cloned,
                                &proof.central_session_id,
                                &presented,
                                &target_machine_id,
                                requested_workspace,
                                requested_kind,
                                &mut context,
                            )
                            .await
                            .map_err(SessionApplyFailure::Store)?;
                        let stored = match outcome {
                            Ok(parent) => ParentPrecheckOutcome::Authorized { parent, now },
                            Err(refusal) => {
                                ParentPrecheckOutcome::Refused(map_auth_refusal(refusal))
                            }
                        };
                        *slot_writer
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(stored);
                        Ok(SessionApplySuccess::Answered(Box::new(placeholder_reply(
                            org_for_reply,
                        ))))
                    })
                })
                .await;

            match tx_result {
                Ok(SessionApplySuccess::AuthorityLapsed(cause)) => {
                    return Ok(TypedCallResult::Refused {
                        reason: LinkCallRefusal::AuthorityLapsed { cause },
                    }
                    .into());
                }
                Ok(SessionApplySuccess::Answered(_)) => {}
                Err(SessionApplyFailure::Store(failure)) => return Err(failure),
                Err(_) => {
                    return Ok(TypedCallResult::Refused {
                        reason: LinkCallRefusal::CentralFault,
                    }
                    .into());
                }
            }

            let Some(precheck) = precheck_slot
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take()
            else {
                return Ok(TypedCallResult::Refused {
                    reason: LinkCallRefusal::CentralFault,
                }
                .into());
            };
            let (parent, now) = match precheck {
                ParentPrecheckOutcome::Authorized { parent, now } => (parent, now),
                ParentPrecheckOutcome::Refused(reason) => {
                    return Ok(answer_reply(CreateRemoteSessionReply::Refused { reason }));
                }
            };

            // Step 2 (no transaction / no turn held): mint attachment-pinned grant & CallMac.
            let reply = self
                .mint_and_execute_remote_create(
                    &target_org,
                    request,
                    parent.resolved_workspace_id,
                    CentralCreateGrantAuthority::ParentSession {
                        requested_kind,
                        parent_central_session_id: parent.parent_central_session_id,
                        parent_attachment: parent.parent_attachment,
                    },
                    (
                        parent.target_enrollment_id,
                        CreateCallerKind::MacSession {
                            target_machine_label: parent.target_machine_label.as_str().to_owned(),
                        },
                    ),
                    now,
                )
                .await?;
            Ok(answer_reply(reply))
        })
    }

    pub(super) fn dispatch_owner_create_session<'call>(
        &'call self,
        organization: &'call OrganizationId,
        caller: OwnerCreateCaller,
        request: CreateRemoteSessionRequest,
    ) -> Pin<
        Box<dyn Future<Output = Result<PersonCreateSessionOutcome, StoreFailure>> + Send + 'call>,
    > {
        let refused = |reason| Ok(PersonCreateSessionOutcome::Refused(reason));
        Box::pin(async move {
            if request.delegate || request.caller_session.is_some() {
                return refused(CreateRemoteSessionRefusal::CallerMismatch {});
            }
            let Some(workspace_id) = request.workspace_id.clone() else {
                return refused(CreateRemoteSessionRefusal::WorkspaceRequired {});
            };
            if is_forbidden_remote_mode(&request.mode) {
                return refused(CreateRemoteSessionRefusal::FullAccessForbidden {});
            }

            // Step 1: Short SQL transaction to read the Owner's membership, the
            // workspace and the target Mac's allowance, and bind their standing.
            let precheck_slot: Arc<Mutex<Option<OwnerPrecheckOutcome>>> =
                Arc::new(Mutex::new(None));
            let slot_writer = Arc::clone(&precheck_slot);
            let inputs = self.inputs.clone();
            let target_machine_id = request.target_machine_id.clone();
            let workspace_for_check = workspace_id.clone();
            let org_for_reply = organization.clone();
            let tx_result = self
                .transactions
                .apply(organization.clone(), move |loan| {
                    Box::pin(async move {
                        let now =
                            EngineTime::from_timestamp_millis(inputs.clock.now().unix_millis())
                                .ok_or(SessionApplyFailure::Terminal(
                                    SessionApplyFault::ApplyingClockOutOfRange,
                                ))?;
                        let outcome = SessionService::in_transaction(loan)
                            .authorize_owner_remote_create(
                                &caller,
                                &target_machine_id,
                                &workspace_for_check,
                            )
                            .await
                            .map_err(SessionApplyFailure::Store)?;
                        let stored = match outcome {
                            Ok((witness, enrollment_id)) => OwnerPrecheckOutcome::Authorized {
                                witness,
                                enrollment_id,
                                now,
                            },
                            Err(RemoteCreateAuthorizationRefusal::NotPermitted) => {
                                OwnerPrecheckOutcome::NotPermitted
                            }
                            Err(refusal) => {
                                OwnerPrecheckOutcome::Refused(map_auth_refusal(refusal))
                            }
                        };
                        *slot_writer
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(stored);
                        Ok(SessionApplySuccess::Answered(Box::new(placeholder_reply(
                            org_for_reply,
                        ))))
                    })
                })
                .await;

            match tx_result {
                Ok(SessionApplySuccess::Answered(_)) => {}
                Err(SessionApplyFailure::Store(failure)) => return Err(failure),
                _ => return Err(StoreFailure::Unavailable),
            }

            let Some(precheck) = precheck_slot
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take()
            else {
                return Err(StoreFailure::Unavailable);
            };
            let (witness, enrollment_id, now) = match precheck {
                OwnerPrecheckOutcome::Authorized {
                    witness,
                    enrollment_id,
                    now,
                } => (witness, enrollment_id, now),
                OwnerPrecheckOutcome::NotPermitted => {
                    return Ok(PersonCreateSessionOutcome::NotPermitted);
                }
                OwnerPrecheckOutcome::Refused(reason) => return refused(reason),
            };

            // Step 2 (no transaction / no turn held): mint Owner grant & CallMac. The
            // target records the verified Person, never its own Owner (DA-R5).
            let membership_generation = witness.membership_generation;
            let reply = self
                .mint_and_execute_remote_create(
                    organization,
                    request,
                    workspace_id.clone(),
                    CentralCreateGrantAuthority::Owner(witness),
                    (enrollment_id, CreateCallerKind::PersonOwner),
                    now,
                )
                .await?;
            Ok(match reply {
                CreateRemoteSessionReply::Created {
                    target,
                    central_session_id,
                    provider_endpoint,
                } => PersonCreateSessionOutcome::Created(PersonCreatedSession {
                    target,
                    central_session_id,
                    provider_endpoint,
                    workspace_id,
                    membership_generation,
                }),
                CreateRemoteSessionReply::Refused { reason } => {
                    PersonCreateSessionOutcome::Refused(reason)
                }
            })
        })
    }

    async fn mint_and_execute_remote_create(
        &self,
        organization: &OrganizationId,
        request: CreateRemoteSessionRequest,
        workspace_id: WorkspaceId,
        authority: CentralCreateGrantAuthority,
        (authorized_enrollment_id, caller): (EnrollmentId, CreateCallerKind),
        now: EngineTime,
    ) -> Result<CreateRemoteSessionReply, StoreFailure> {
        let (target_enrollment_id, vocabulary) = match self
            .remote_create_transport
            .target_enrollment_for_create(organization, &request.target_machine_id)
            .await
        {
            Ok(enrollment_id) => enrollment_id,
            Err(error) => {
                return Ok(CreateRemoteSessionReply::Refused {
                    reason: caller.refusal(error),
                });
            }
        };

        if target_enrollment_id != authorized_enrollment_id {
            return Ok(CreateRemoteSessionReply::Refused {
                reason: CreateRemoteSessionRefusal::MachineOffline {},
            });
        }
        if vocabulary < central_link_protocol::MacVocabulary::V3
            && (request.agent_program == fleet_identity_protocol::HarnessKind::Codex
                || matches!(
                    authority,
                    CentralCreateGrantAuthority::ParentSession {
                        requested_kind: GrantedSessionKind::Ordinary,
                        ..
                    }
                ))
        {
            return Ok(CreateRemoteSessionReply::Refused {
                reason: caller.requires_update(),
            });
        }
        let creator = match &authority {
            CentralCreateGrantAuthority::ParentSession {
                requested_kind: GrantedSessionKind::Ordinary,
                parent_central_session_id,
                ..
            } => RemoteCreateCreator::OrdinarySessionCreator {
                creator_central_session_id: parent_central_session_id.clone(),
            },
            CentralCreateGrantAuthority::Owner(witness) => RemoteCreateCreator::Person {
                person_id: witness.person_id.clone(),
            },
            CentralCreateGrantAuthority::ParentSession {
                parent_central_session_id,
                ..
            } => RemoteCreateCreator::ParentSession {
                parent_central_session_id: parent_central_session_id.clone(),
            },
        };
        let mut grant_bytes = Zeroizing::new([0_u8; 32]);
        if (self.inputs.fill_secret)(&mut grant_bytes).is_err() {
            return Err(StoreFailure::Unavailable);
        }
        let grant = SessionCreateGrant::from_bytes(&grant_bytes);
        let expires_at = EngineTime::from_timestamp_millis(
            now.timestamp_millis()
                .saturating_add(DEFAULT_REMOTE_CREATE_GRANT_TTL_MS),
        )
        .ok_or(StoreFailure::Unavailable)?;

        let grant_guard = self.pending_create_grants.register(
            &grant,
            PendingCreateGrantBinding {
                execution: fleet_identity_protocol::SessionStartExecution::new(
                    request.operation_id.clone(),
                    request.mode.clone(),
                    request.access,
                )
                .map_err(|_| StoreFailure::Unavailable)?,
                organization_id: organization.clone(),
                target_machine_id: request.target_machine_id.clone(),
                target_enrollment_id: target_enrollment_id.clone(),
                workspace_id: workspace_id.clone(),
                agent_program: request.agent_program.clone(),
                authority,
                now,
                expires_at,
            },
        );

        let target = CreateSessionTarget {
            organization_id: organization.clone(),
            machine_id: request.target_machine_id,
            enrollment_id: target_enrollment_id,
        };
        let target_machine_id = target.machine_id.clone();
        let execute = ExecuteCreateSession {
            operation_id: request.operation_id,
            grant,
            workspace_id,
            agent_program: request.agent_program,
            working_directory: request.working_directory,
            access: request.access,
            mode: request.mode,
            model: request.model,
            effort: request.effort,
            fast: request.fast,
            work_roots: request.work_roots,
            creator,
        };

        match self
            .remote_create_transport
            .execute_create_session(target, execute)
            .await
        {
            Ok(ExecuteCreateSessionReply::Created {
                session,
                central_session_id,
                provider_endpoint,
            }) => {
                if session.machine_id != target_machine_id
                    || !grant_guard.verify_settled(
                        &central_session_id,
                        &target_machine_id,
                        &session.session_id,
                    )
                {
                    return Ok(CreateRemoteSessionReply::Refused {
                        reason: CreateRemoteSessionRefusal::execution_failed(
                            "remote create reply did not match a session committed under this Central grant",
                        ),
                    });
                }
                Ok(CreateRemoteSessionReply::Created {
                    target: session,
                    central_session_id,
                    provider_endpoint,
                })
            }
            Ok(ExecuteCreateSessionReply::Refused { reason }) => {
                Ok(CreateRemoteSessionReply::Refused { reason })
            }
            Err(error) => Ok(CreateRemoteSessionReply::Refused {
                reason: caller.refusal(error),
            }),
        }
    }
}

fn placeholder_reply(organization_id: OrganizationId) -> CentralCallReply {
    CreateSessionRpc::reply(Envelope {
        target: organization_id,
        body: CreateRemoteSessionReply::Refused {
            reason: CreateRemoteSessionRefusal::AuthenticationRequired {},
        },
    })
}

fn map_auth_refusal(refusal: RemoteCreateAuthorizationRefusal) -> CreateRemoteSessionRefusal {
    match refusal {
        // A Parent never reaches the Owner's membership check; an Owner's
        // refusal is answered `NotPermitted` on the link before this map.
        RemoteCreateAuthorizationRefusal::AuthenticationRequired
        | RemoteCreateAuthorizationRefusal::NotPermitted => {
            CreateRemoteSessionRefusal::AuthenticationRequired {}
        }
        RemoteCreateAuthorizationRefusal::ParentNotActive => {
            CreateRemoteSessionRefusal::ParentNotActive {}
        }
        RemoteCreateAuthorizationRefusal::CreatorNotAllowed => {
            CreateRemoteSessionRefusal::CreatorNotAllowed {}
        }
        RemoteCreateAuthorizationRefusal::WorkspaceNotFound => {
            CreateRemoteSessionRefusal::WorkspaceNotFound {}
        }
        RemoteCreateAuthorizationRefusal::WorkspaceNotActive => {
            CreateRemoteSessionRefusal::WorkspaceNotActive {}
        }
        RemoteCreateAuthorizationRefusal::WorkspaceNotAllowed => {
            CreateRemoteSessionRefusal::WorkspaceNotAllowed {}
        }
        RemoteCreateAuthorizationRefusal::MachineOffline => {
            CreateRemoteSessionRefusal::MachineOffline {}
        }
        RemoteCreateAuthorizationRefusal::MachineOwnerNotMember => {
            CreateRemoteSessionRefusal::MachineOwnerNotMember {}
        }
        RemoteCreateAuthorizationRefusal::CrossWorkspaceDelegateDenied => {
            CreateRemoteSessionRefusal::CrossWorkspaceDelegateDenied {}
        }
    }
}

#[cfg(test)]
#[path = "session_create_dispatch_test.rs"]
mod tests;
