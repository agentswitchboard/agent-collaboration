//! Apply signed person-link authority to the owning organization's live floors.

mod change_record_projection;
mod machine_management;
mod machine_revocation;

use crate::{
    AdminRefusal, OrganizationAdminResult, PersonApprovalAnswer, WorkspaceRuntime,
    organization_authority::SignInVerification, organization_authority_cache::StampStanding,
    organization_workspace_plans::apply_workspace_create,
    person_approval_application::PersonApprovalApplication, person_request::CreateWorkspaceRequest,
};
use central_link_protocol::{
    CentralCallReply, CentralLinkRpc, CorrelationId, DataFrame, LinkCallRefusal, LinkFrame,
    TypedCallResult,
    person_link_rpc::{
        CreateOrganizationWorkspace, CreateOrganizationWorkspaceRefusal,
        CreateOrganizationWorkspaceResult, CreateOrganizationWorkspaceRpc, DecidePersonApprovalRpc,
        ListOrganizationMachinesRpc, ListOrganizationWorkspaces, ListOrganizationWorkspacesRpc,
        ListPersonApprovalsRpc, LookupOrganizationWorkspace, LookupOrganizationWorkspaceResult,
        LookupOrganizationWorkspaceRpc, OrganizationReadRefusal, OrganizationWorkspace,
        OrganizationWorkspacePage, OrganizationWorkspaceState, ReadOrganizationChangeRecordsRpc,
        ReadPersonApprovalRpc, RevokeOrganizationMachineEnrollmentRpc,
        SetMachineWorkspaceAllowanceRpc, SwitchboardBotRpc, WorkspaceCollaborationRpc,
    },
};
use central_person_link::{PersonFrame, PersonSocketAttachment, dispatch};
use central_storage::{AlarmUpdate, BatchOutcome, StatementBatch, StoreFailure};
use fleet_identity_protocol::OrganizationId;
use fleet_rpc::Envelope;
use fleet_runtime_ports::{CentralStore, WorkspaceStores, workspace_decode_error::corrupt};
use fleet_signin::{
    FleetPermission,
    authorization_floor_store::{
        organization_guard, person_guard, read_organization_floor, read_person_floor,
    },
    person_link_token_store::claim_person_link_token,
    person_proof::{
        AdmissionRefusal, OrganizationFloor, PersonClientType, PersonFloor, PersonRequestRefusal,
        SECOND_FACTOR_WINDOW_SECONDS,
    },
};

pub enum PersonLinkAdmission {
    Admitted(PersonSocketAttachment),
    Refused,
}

pub enum PersonSocketRegistration<T> {
    Registered(T),
    Stale,
}

pub enum PersonLinkReply {
    Frames(Vec<LinkFrame>),
    Reconnect,
    ProtocolViolation,
}

/// What central can say about one person's link from its stored floors.
enum PersonLinkFloors {
    /// Both floors are stored under a valid stamp.
    Ready(OrganizationFloor, PersonFloor),
    /// Central can judge this organization and does not admit this person:
    /// another organization, or no floor for the person.
    PersonRefused,
    /// Central has no standing for the organization yet: its stamp is not
    /// valid, or its organization floor is missing. Answered as unavailable.
    OrganizationUnavailable,
}

impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    /// Admits a bearer presented on `client`'s route: its signature and claims,
    /// then the live floors, then its one use. A bearer is recorded as used only
    /// once central can judge the organization, so a 503 never spends it.
    pub async fn admit_person_link(
        &self,
        client: PersonClientType,
        token: &str,
    ) -> Result<PersonLinkAdmission, StoreFailure> {
        let check = self
            .signin_authority
            .check()
            .ok_or(StoreFailure::Unavailable)?;
        self.admit_person_link_with_verifier(client, token, check.as_ref())
            .await
    }

    /// Reverify the upgrade inside admission with the host's request-scoped verifier.
    pub async fn admit_person_link_with_verifier(
        &self,
        client: PersonClientType,
        token: &str,
        check: &dyn SignInVerification,
    ) -> Result<PersonLinkAdmission, StoreFailure> {
        let checked = match check
            .verify_person_link(token, client, self.execution.organization())
            .await
        {
            Ok(checked) => checked,
            Err(PersonRequestRefusal::VerificationUnavailable | PersonRequestRefusal::Policy) => {
                return Err(StoreFailure::Unavailable);
            }
            Err(_) => return Ok(PersonLinkAdmission::Refused),
        };
        let _turn = self.execution.take_central_turn().await;
        let (organization, person) = match self
            .person_link_floors(&checked.facts().organization_id, &checked.facts().person_id)
            .await?
        {
            PersonLinkFloors::Ready(organization, person) => (organization, person),
            PersonLinkFloors::PersonRefused => return Ok(PersonLinkAdmission::Refused),
            // Central cannot judge anyone in this organization yet; sign-in's
            // guard recovers on this, not on a refusal.
            PersonLinkFloors::OrganizationUnavailable => return Err(StoreFailure::Unavailable),
        };
        let now = self.execution.clock().now().unix_millis();
        let Some(connection) = PersonSocketAttachment::admit(
            &checked,
            self.execution.organization(),
            now,
            &organization,
            &person,
            self.execution.ids().new_id(),
        ) else {
            return Ok(PersonLinkAdmission::Refused);
        };
        // Prune and claim in one batch, still inside this organization turn.
        let statements =
            claim_person_link_token(checked.token_id(), checked.token_expires_at_ms(), now)?;
        match self
            .execution
            .statement_host()
            .run_batch(StatementBatch {
                statements: statements.into(),
                alarm: AlarmUpdate::Unchanged,
            })
            .await?
        {
            BatchOutcome::Applied { .. } => Ok(PersonLinkAdmission::Admitted(connection)),
            // The bearer was already used: a replay, refused like any other bearer.
            BatchOutcome::GuardFailed { .. } | BatchOutcome::ConstraintViolated { .. } => {
                Ok(PersonLinkAdmission::Refused)
            }
            BatchOutcome::StatementRejected { .. } => Err(StoreFailure::Unavailable),
        }
    }

    /// Register the physical socket under the same turn that advances a revision.
    pub async fn register_person_socket<T>(
        &self,
        connection: &PersonSocketAttachment,
        register: impl FnOnce() -> T,
    ) -> Result<PersonSocketRegistration<T>, StoreFailure> {
        let _turn = self.execution.take_central_turn().await;
        if self.current_person_link_floors(connection).await?.is_none() {
            return Ok(PersonSocketRegistration::Stale);
        }
        Ok(PersonSocketRegistration::Registered(register()))
    }

    async fn person_link_floors(
        &self,
        organization: &fleet_identity_protocol::OrganizationId,
        person_id: &workspace_ids::PersonId,
    ) -> Result<PersonLinkFloors, StoreFailure> {
        if organization != self.execution.organization() {
            return Ok(PersonLinkFloors::PersonRefused);
        }
        self.prepare_signin_authority().await?;
        let store = self.execution.statement_host();
        let organization_floor = read_organization_floor(store, organization.as_str()).await?;
        let person_floor =
            read_person_floor(store, organization.as_str(), person_id.as_str()).await?;
        let standing = self.signin_authority.standing(self.execution.clock().now());
        Ok(match (standing, organization_floor, person_floor) {
            (StampStanding::Valid, Some(organization), Some(person)) => {
                PersonLinkFloors::Ready(organization, person)
            }
            (StampStanding::Valid, Some(_), None) => PersonLinkFloors::PersonRefused,
            _ => PersonLinkFloors::OrganizationUnavailable,
        })
    }

    async fn current_person_link_floors(
        &self,
        attachment: &PersonSocketAttachment,
    ) -> Result<Option<(OrganizationFloor, PersonFloor)>, StoreFailure> {
        if !attachment.is_current(self.execution.clock().now().unix_millis()) {
            return Ok(None);
        }
        // A registered socket is stale unless central can still admit it now.
        Ok(
            match self
                .person_link_floors(attachment.organization(), attachment.person())
                .await?
            {
                PersonLinkFloors::Ready(organization, person)
                    if attachment.still_matches(&organization, &person)
                        && attachment.is_current(self.execution.clock().now().unix_millis()) =>
                {
                    Some((organization, person))
                }
                PersonLinkFloors::Ready(..)
                | PersonLinkFloors::PersonRefused
                | PersonLinkFloors::OrganizationUnavailable => None,
            },
        )
    }

    pub async fn handle_person_link_text(
        &self,
        connection: &PersonSocketAttachment,
        text: &str,
    ) -> Result<PersonLinkReply, StoreFailure> {
        let request = dispatch(connection, text);
        #[cfg(feature = "test-support")]
        if matches!(&request, PersonFrame::Approval { .. }) {
            self.execution
                .pause_points()
                .reached_central(fleet_runtime::PausePoint::BeforePersonApprovalTurn)
                .await;
        }
        let turn = self.execution.take_central_turn().await;
        let Some((organization, person)) = self.current_person_link_floors(connection).await?
        else {
            return Ok(PersonLinkReply::Reconnect);
        };
        Ok(match request {
            PersonFrame::Reply(frames) => PersonLinkReply::Frames(frames),
            PersonFrame::ProtocolViolation => PersonLinkReply::ProtocolViolation,
            PersonFrame::CreateWorkspace {
                correlation,
                request,
            } => {
                let now = self.execution.now()?;
                if !connection.is_current(now.timestamp_millis()) {
                    return Ok(PersonLinkReply::Reconnect);
                }
                let answer = self
                    .create_workspace_on_person_link(
                        connection,
                        request.body,
                        now,
                        &organization,
                        &person,
                    )
                    .await;
                drop(turn);
                let _ = self.after_event().await;
                let result = match answer {
                    Ok(answer) => TypedCallResult::Answered {
                        reply: CreateOrganizationWorkspaceRpc::reply(Envelope {
                            target: request.target,
                            body: answer,
                        }),
                    },
                    Err(_) => TypedCallResult::Refused {
                        reason: LinkCallRefusal::CentralFault,
                    },
                };
                person_call_reply(correlation, result)
            }
            PersonFrame::RevokeMachineEnrollment {
                correlation,
                request,
            } => {
                let now = self.execution.now()?;
                if !connection.is_current(now.timestamp_millis()) {
                    return Ok(PersonLinkReply::Reconnect);
                }
                let answer = self
                    .revoke_machine_enrollment_on_person_link(
                        connection,
                        request.body,
                        now,
                        &organization,
                        &person,
                    )
                    .await;
                drop(turn);
                let _ = self.after_event().await;
                committed_write_reply::<RevokeOrganizationMachineEnrollmentRpc>(
                    correlation,
                    request.target,
                    answer,
                )?
            }
            PersonFrame::SetMachineWorkspaceAllowance {
                correlation,
                request,
            } => {
                let now = self.execution.now()?;
                if !connection.is_current(now.timestamp_millis()) {
                    return Ok(PersonLinkReply::Reconnect);
                }
                let answer = self
                    .set_machine_workspace_allowance_on_person_link(
                        connection,
                        request.body,
                        now,
                        &organization,
                        &person,
                    )
                    .await;
                drop(turn);
                let _ = self.after_event().await;
                committed_write_reply::<SetMachineWorkspaceAllowanceRpc>(
                    correlation,
                    request.target,
                    answer,
                )?
            }
            PersonFrame::ListMachines {
                correlation,
                request,
            } => organization_read_reply::<ListOrganizationMachinesRpc>(
                correlation,
                request.target,
                self.read_machine_page_on_person_link(request.body).await,
            ),
            PersonFrame::ListWorkspaces {
                correlation,
                request,
            } => organization_read_reply::<ListOrganizationWorkspacesRpc>(
                correlation,
                request.target,
                self.read_person_workspace_page(request.body).await,
            ),
            PersonFrame::LookupWorkspace {
                correlation,
                request,
            } => organization_read_reply::<LookupOrganizationWorkspaceRpc>(
                correlation,
                request.target,
                self.lookup_workspace_on_person_link(connection, request.body)
                    .await,
            ),
            PersonFrame::ReadChangeRecords {
                correlation,
                request,
            } => organization_read_reply::<ReadOrganizationChangeRecordsRpc>(
                correlation,
                request.target,
                self.read_change_records_on_person_link(connection, request.body)
                    .await,
            ),
            PersonFrame::WorkspaceCollaboration {
                correlation,
                request,
            } => {
                let now = self.execution.now()?;
                if !connection.is_current(now.timestamp_millis()) {
                    return Ok(PersonLinkReply::Reconnect);
                }
                let is_read = matches!(
                    request.body,
                    workspace_model::workspace_collaboration_wire::WorkspaceCollaborationOperation::List { .. }
                        | workspace_model::workspace_collaboration_wire::WorkspaceCollaborationOperation::ListSharedThreads { .. }
                );
                if is_read {
                    if !connection.permits(FleetPermission::ViewOrganization) {
                        return Ok(person_call_reply(
                            correlation,
                            TypedCallResult::Refused {
                                reason: LinkCallRefusal::NotPermitted,
                            },
                        ));
                    }
                    let command = workspace_model::workspace_collaboration_wire::WorkspaceCollaborationCommand {
                        caller: workspace_model::workspace_collaboration_wire::CollaborationCaller::Person {
                            person_id: connection.person().clone(),
                        },
                        operation: request.body,
                    };
                    organization_read_reply::<WorkspaceCollaborationRpc>(
                        correlation,
                        request.target,
                        self.execute_workspace_collaboration_held(command, Vec::new(), now)
                            .await
                            .map(Box::new),
                    )
                } else {
                    if !connection.permits(FleetPermission::CreateWorkspace)
                        || !connection.has_fresh_second_factor(now.timestamp_millis())
                    {
                        return Ok(person_call_reply(
                            correlation,
                            TypedCallResult::Refused {
                                reason: LinkCallRefusal::NotPermitted,
                            },
                        ));
                    }
                    let organization_id = connection.organization().as_str();
                    let floor_guards = vec![
                        organization_guard(organization_id, &organization)?,
                        person_guard(organization_id, connection.person().as_str(), &person)?,
                    ];
                    let command = workspace_model::workspace_collaboration_wire::WorkspaceCollaborationCommand {
                        caller: workspace_model::workspace_collaboration_wire::CollaborationCaller::Person {
                            person_id: connection.person().clone(),
                        },
                        operation: request.body,
                    };
                    let answer = self
                        .execute_workspace_collaboration_held(command, floor_guards, now)
                        .await
                        .map(Box::new);
                    drop(turn);
                    let _ = self.after_event().await;
                    committed_write_reply::<WorkspaceCollaborationRpc>(
                        correlation,
                        request.target,
                        answer,
                    )?
                }
            }
            PersonFrame::SwitchboardBot {
                correlation,
                request,
            } => {
                let now = self.execution.now()?;
                if !connection.is_current(now.timestamp_millis()) {
                    return Ok(PersonLinkReply::Reconnect);
                }
                let is_read = request.body.mutation_request_id().is_none();
                if is_read {
                    if !connection.permits(FleetPermission::ViewOrganization) {
                        return Ok(person_call_reply(
                            correlation,
                            TypedCallResult::Refused {
                                reason: LinkCallRefusal::NotPermitted,
                            },
                        ));
                    }
                    let command =
                        workspace_model::switchboard_bot_wire::SwitchboardBotCommand {
                            caller: workspace_model::workspace_collaboration_wire::CollaborationCaller::Person {
                                person_id: connection.person().clone(),
                            },
                            operation: request.body,
                        };
                    organization_read_reply::<SwitchboardBotRpc>(
                        correlation,
                        request.target,
                        self.execute_switchboard_bot_held(command, Vec::new(), now)
                            .await
                            .map(Box::new),
                    )
                } else {
                    if !connection.permits(FleetPermission::CreateWorkspace)
                        || !connection.has_fresh_second_factor(now.timestamp_millis())
                    {
                        return Ok(person_call_reply(
                            correlation,
                            TypedCallResult::Refused {
                                reason: LinkCallRefusal::NotPermitted,
                            },
                        ));
                    }
                    let organization_id = connection.organization().as_str();
                    let floor_guards = vec![
                        organization_guard(organization_id, &organization)?,
                        person_guard(organization_id, connection.person().as_str(), &person)?,
                    ];
                    let command =
                        workspace_model::switchboard_bot_wire::SwitchboardBotCommand {
                            caller: workspace_model::workspace_collaboration_wire::CollaborationCaller::Person {
                                person_id: connection.person().clone(),
                            },
                            operation: request.body,
                        };
                    let answer = self
                        .execute_switchboard_bot_held(command, floor_guards, now)
                        .await
                        .map(Box::new);
                    drop(turn);
                    let _ = self.after_event().await;
                    committed_write_reply::<SwitchboardBotRpc>(correlation, request.target, answer)?
                }
            }
            PersonFrame::Approval {
                correlation,
                operation,
            } => {
                let result = self
                    .commit_person_approval(
                        turn,
                        PersonApprovalApplication::from_person_link(connection, operation),
                    )
                    .await;
                let _ = self.after_event().await;
                match result {
                    Ok(answer) => approval_reply(correlation, connection.organization(), answer),
                    // The caller has no definitive answer and can reconcile with the
                    // same operation ID.
                    Err(
                        error
                        @ (StoreFailure::AnswerLost | StoreFailure::AlarmUnpublishable { .. }),
                    ) => {
                        return Err(error);
                    }
                    Err(_) => person_call_reply(
                        correlation,
                        TypedCallResult::Refused {
                            reason: LinkCallRefusal::CentralFault,
                        },
                    ),
                }
            }
        })
    }

    async fn create_workspace_on_person_link(
        &self,
        connection: &PersonSocketAttachment,
        request: CreateOrganizationWorkspace,
        now: workspace_model::Timestamp,
        organization: &OrganizationFloor,
        person: &PersonFloor,
    ) -> Result<CreateOrganizationWorkspaceResult, StoreFailure> {
        use CreateOrganizationWorkspaceRefusal as Refusal;
        use CreateOrganizationWorkspaceResult::{Created, Refused};
        if !connection.permits(FleetPermission::CreateWorkspace) {
            return Ok(Refused {
                reason: Refusal::NotPermitted {},
            });
        }
        if !connection.has_fresh_second_factor(now.timestamp_millis()) {
            let within_seconds = u32::try_from(SECOND_FACTOR_WINDOW_SECONDS)
                .ok()
                .and_then(std::num::NonZeroU32::new)
                .ok_or(StoreFailure::Unavailable)?;
            return Ok(Refused {
                reason: Refusal::SecondFactorRequired { within_seconds },
            });
        }
        let organization_id = connection.organization().as_str();
        let statements = vec![
            organization_guard(organization_id, organization)?,
            person_guard(organization_id, connection.person().as_str(), person)?,
        ];
        let request = CreateWorkspaceRequest {
            organization_id: connection.organization().clone(),
            operation_id: String::from(request.operation_id)
                .try_into()
                .map_err(|_| corrupt("workspace.create.operation_id"))?,
            name: String::from(request.name)
                .try_into()
                .map_err(|_| corrupt("workspace.create.name"))?,
            description: request.description.into(),
        };
        match apply_workspace_create(self, connection.person(), &request, now, statements).await? {
            OrganizationAdminResult::Applied { workspace } => Ok(Created {
                workspace: project_workspace(workspace)?,
            }),
            OrganizationAdminResult::Refused {
                reason: AdminRefusal::NameInUse,
            } => Ok(Refused {
                reason: Refusal::NameInUse {},
            }),
            OrganizationAdminResult::Refused {
                reason: AdminRefusal::Conflict,
            } => Ok(Refused {
                reason: Refusal::Conflict {},
            }),
            OrganizationAdminResult::Refused { .. } => Err(corrupt("workspace.create.result")),
        }
    }

    async fn lookup_workspace_on_person_link(
        &self,
        connection: &PersonSocketAttachment,
        request: LookupOrganizationWorkspace,
    ) -> Result<LookupOrganizationWorkspaceResult, StoreFailure> {
        use LookupOrganizationWorkspaceResult::{Absent, Found, Refused};
        if !connection.permits(FleetPermission::ViewOrganization) {
            return Ok(Refused {
                reason: OrganizationReadRefusal::NotPermitted {},
            });
        }
        Ok(
            match self
                .find_organization_workspace(&request.workspace_id)
                .await?
            {
                Some(workspace) => Found {
                    workspace: project_workspace(workspace)?,
                },
                None => Absent {},
            },
        )
    }

    async fn read_person_workspace_page(
        &self,
        request: ListOrganizationWorkspaces,
    ) -> Result<OrganizationWorkspacePage, StoreFailure> {
        let after = request
            .after
            .map(|cursor| message_board::WorkspaceId::try_from(String::from(cursor)))
            .transpose()
            .map_err(|_| corrupt("directory_workspaces.workspace_id"))?;
        let page = self
            .list_organization_workspaces(after.as_ref(), request.limit.into())
            .await?;
        Ok(OrganizationWorkspacePage {
            next: page.next.map(project_workspace_id).transpose()?,
            workspaces: page
                .workspaces
                .into_iter()
                .map(project_workspace)
                .collect::<Result<_, StoreFailure>>()?,
        })
    }
}

fn organization_read_reply<Rpc: CentralLinkRpc>(
    correlation_id: CorrelationId,
    target: Rpc::Target,
    answer: Result<Rpc::Reply, StoreFailure>,
) -> PersonLinkReply {
    let result = match answer {
        Ok(body) => TypedCallResult::Answered {
            reply: Rpc::reply(Envelope { target, body }),
        },
        Err(_) => TypedCallResult::Refused {
            reason: LinkCallRefusal::CentralFault,
        },
    };
    person_call_reply(correlation_id, result)
}

/// A write that may have committed before its answer was lost, or before its
/// alarm published, gets no answer: `CentralFault` would claim a rollback, and a
/// retry with the same operation reads the stored outcome.
fn committed_write_reply<Rpc: CentralLinkRpc>(
    correlation_id: CorrelationId,
    target: Rpc::Target,
    answer: Result<Rpc::Reply, StoreFailure>,
) -> Result<PersonLinkReply, StoreFailure> {
    match answer {
        Err(error @ (StoreFailure::AnswerLost | StoreFailure::AlarmUnpublishable { .. })) => {
            Err(error)
        }
        answer => Ok(organization_read_reply::<Rpc>(
            correlation_id,
            target,
            answer,
        )),
    }
}

fn person_call_reply(
    correlation_id: CorrelationId,
    result: TypedCallResult<CentralCallReply>,
) -> PersonLinkReply {
    PersonLinkReply::Frames(vec![LinkFrame::Data(DataFrame::CentralCallReply {
        correlation_id,
        result: Box::new(result),
    })])
}

fn project_workspace_id(
    id: message_board::WorkspaceId,
) -> Result<workspace_ids::WorkspaceId, StoreFailure> {
    workspace_ids::WorkspaceId::try_from(String::from(id))
        .map_err(|_| corrupt("directory_workspaces.workspace_id"))
}

fn project_workspace(
    workspace: fleet_contracts::WorkspaceView,
) -> Result<OrganizationWorkspace, StoreFailure> {
    Ok(OrganizationWorkspace {
        workspace_id: project_workspace_id(workspace.workspace_id)?,
        name: workspace_model::ResourceName::try_from(String::from(workspace.name))
            .map_err(|_| corrupt("directory_workspaces.name"))?,
        description: workspace_model::Description::try_from(String::from(workspace.description))
            .map_err(|_| corrupt("directory_workspaces.description"))?,
        state: match workspace.state {
            message_board::WorkspaceState::Active => OrganizationWorkspaceState::Active,
            message_board::WorkspaceState::Archiving => OrganizationWorkspaceState::Archiving,
            message_board::WorkspaceState::Archived => OrganizationWorkspaceState::Archived,
        },
    })
}

fn approval_reply(
    correlation: CorrelationId,
    organization: &OrganizationId,
    answer: PersonApprovalAnswer,
) -> PersonLinkReply {
    let target = organization.clone();
    let reply = match answer {
        PersonApprovalAnswer::List(body) => {
            ListPersonApprovalsRpc::reply(Envelope { target, body })
        }
        PersonApprovalAnswer::Read(body) => ReadPersonApprovalRpc::reply(Envelope {
            target,
            body: Box::new(body),
        }),
        PersonApprovalAnswer::Decide(body) => {
            DecidePersonApprovalRpc::reply(Envelope { target, body })
        }
        PersonApprovalAnswer::Refused(AdmissionRefusal::NotPermitted) => {
            return person_call_reply(
                correlation,
                TypedCallResult::Refused {
                    reason: LinkCallRefusal::NotPermitted,
                },
            );
        }
        PersonApprovalAnswer::Refused(
            AdmissionRefusal::Expired | AdmissionRefusal::RefreshRequired,
        ) => {
            return PersonLinkReply::Reconnect;
        }
        PersonApprovalAnswer::Refused(
            AdmissionRefusal::AuthorizationSyncRequired
            | AdmissionRefusal::SecondFactorRequired
            | AdmissionRefusal::RequestTime
            | AdmissionRefusal::RequestReused,
        ) => {
            return person_call_reply(
                correlation,
                TypedCallResult::Refused {
                    reason: LinkCallRefusal::CentralFault,
                },
            );
        }
    };
    person_call_reply(correlation, TypedCallResult::Answered { reply })
}
