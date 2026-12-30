//! Commit a signed-in person’s session change, then signal the current Mac.
use super::{
    ApplyingIds, Arc, CentralLinkRpc, CentralTransaction, ColumnIndex, Database, Decode, Encode,
    EngineTime, Envelope, IntoArguments, LinkCallRefusal, OrganizationApprovalTransactions,
    OrganizationLinkDispatcher, RemoteCreateMacTransport, SessionService, SessionServiceError,
    StoreFailure, Type, TypedCallResult, ValidatedMachineConnection,
};
use crate::{ApprovalAlarmPublication, approval_authority_end::settlement_store_failure};
use central_link_protocol::{
    MacCall, MacCallReply,
    person_link_rpc::{PersonCloseSessionRpc, PersonReopenSessionRpc, PersonSessionControlReply},
    session_create_rpc::CreateSessionTarget,
    session_remote_ops_rpc::{
        ControlSession, ControlSessionReply, ControlSessionScope, RemoteSessionAction,
    },
};
use collaboration_central_core::{
    AdmittedPersonSessionControl, CentralCallDispatch, LinkCallCompletion,
};
use fleet_actor_identity::{RemoteControlAction, RemoteControlDecision};
use fleet_approvals::{ApprovalApplyFailure, ApprovalStoreTransaction};

pub(super) fn recover_controls(
    transport: Arc<dyn RemoteCreateMacTransport>,
    machine: ValidatedMachineConnection,
) -> LinkCallCompletion {
    let target = CreateSessionTarget {
        organization_id: machine.organization_id().clone(),
        machine_id: machine.machine_id().clone(),
        enrollment_id: machine.enrollment_id().clone(),
    };
    Box::pin(async move {
        let body = ControlSession {
            scope: ControlSessionScope::FullSync {},
        };
        let _ = transport
            .execute_session_call(MacCall::ControlSession(Envelope { target, body }))
            .await;
    })
}

impl<Transactions: Sync, Approvals, Db> OrganizationLinkDispatcher<Transactions, Approvals>
where
    Approvals: OrganizationApprovalTransactions,
    for<'loan> Approvals::Transaction<'loan>: CentralTransaction<Database = Db>,
    Db: Database,
    Db::Arguments: IntoArguments<Db>,
    String: Type<Db> + for<'query> Encode<'query, Db> + for<'row> Decode<'row, Db>,
    Option<String>: Type<Db> + for<'query> Encode<'query, Db> + for<'row> Decode<'row, Db>,
    Option<i64>: Type<Db> + for<'query> Encode<'query, Db> + for<'row> Decode<'row, Db>,
    i64: Type<Db> + for<'query> Encode<'query, Db> + for<'row> Decode<'row, Db>,
    for<'row> &'row str: ColumnIndex<Db::Row>,
{
    pub(super) async fn apply_person_session_control(
        &self,
        call: AdmittedPersonSessionControl,
    ) -> CentralCallDispatch {
        let AdmittedPersonSessionControl {
            connection,
            membership,
            floor_guards,
            target,
            action,
        } = call;
        let organization = connection.organization().clone();
        let address = target.address.clone();
        let inputs = self.inputs.clone();
        let committed = self
            .approvals
            .transactions
            .apply_approval(
                organization.clone(),
                ApprovalAlarmPublication::WithCommit,
                move |loan| {
                    Box::pin(async move {
                        for guard in floor_guards {
                            let rows = loan.execute_approval_statement(guard.statement).await?;
                            if !guard.expect.admits(rows) {
                                return Ok(RemoteControlDecision::NotAuthorized);
                            }
                        }
                        let now_ms = inputs.clock.now().unix_millis();
                        if !connection.is_current(now_ms) {
                            return Ok(RemoteControlDecision::NotAuthorized);
                        }
                        let now = EngineTime::from_timestamp_millis(now_ms)
                            .ok_or(StoreFailure::Unavailable)?;
                        let mut ids = ApplyingIds(inputs.ids.as_ref());
                        let mut context = central_engine_model::Context { now, ids: &mut ids };
                        let operation = match action {
                            RemoteSessionAction::Close => RemoteControlAction::Close,
                            RemoteSessionAction::Reopen => RemoteControlAction::Reopen,
                        };
                        SessionService::in_transaction(loan)
                            .control_person_session(
                                connection.person(),
                                (&target.workspace_id, membership),
                                (
                                    &target.address,
                                    &target.central_session_id,
                                    target.attachment_generation,
                                ),
                                operation,
                                &mut context,
                            )
                            .await
                            .map_err(|error| {
                                ApprovalApplyFailure::Store(match error {
                                    SessionServiceError::Store(failure) => failure,
                                    SessionServiceError::SecretUnavailable => {
                                        StoreFailure::Unavailable
                                    }
                                    SessionServiceError::TimeOutOfRange
                                    | SessionServiceError::InvalidSessionId
                                    | SessionServiceError::Machine(_) => {
                                        fleet_runtime_ports::workspace_decode_error::corrupt(
                                            "actor_machine_sessions.control",
                                        )
                                    }
                                })
                            })
                    })
                },
            )
            .await
            .map_err(settlement_store_failure)?;
        if let Some(reason) = committed.publication_failure {
            return Err(StoreFailure::AlarmUnpublishable { reason });
        }
        let body = match committed.output {
            RemoteControlDecision::NotAuthorized | RemoteControlDecision::CrossWorkspaceDenied => {
                return Ok(TypedCallResult::Refused {
                    reason: LinkCallRefusal::NotPermitted,
                });
            }
            RemoteControlDecision::SessionEnded => PersonSessionControlReply::SessionEnded {},
            RemoteControlDecision::NotFound => PersonSessionControlReply::SessionNotFound {},
            RemoteControlDecision::Saved {
                session_id,
                enrollment_id,
                ..
            } => {
                let target = CreateSessionTarget {
                    organization_id: organization.clone(),
                    machine_id: address.machine_id,
                    enrollment_id,
                };
                let scope = ControlSessionScope::Single {
                    central_session_id: session_id,
                    target_session_id: address.session_id,
                };
                let call = MacCall::ControlSession(Envelope {
                    target: target.clone(),
                    body: ControlSession { scope },
                });
                let target_notified = matches!(
                    self.remote_create_transport.execute_session_call(call).await,
                    Ok(MacCallReply::ControlSession(answer)) if answer.target == target &&
                        matches!(answer.body,ControlSessionReply::Synced {})
                );
                PersonSessionControlReply::Saved { target_notified }
            }
        };
        let reply = Envelope {
            target: organization,
            body,
        };
        Ok(TypedCallResult::Answered {
            reply: match action {
                RemoteSessionAction::Close => PersonCloseSessionRpc::reply(reply),
                RemoteSessionAction::Reopen => PersonReopenSessionRpc::reply(reply),
            },
        })
    }
}
