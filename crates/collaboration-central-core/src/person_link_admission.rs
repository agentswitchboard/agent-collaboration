//! Apply signed person-link authority to the owning organization's live floors.

mod change_record_projection;
mod machine_management;
mod machine_revocation;
mod organization_workspaces;
mod owner_decision;
mod replies;
mod session_create;
mod session_reattachment;
mod workspace_governance;

use replies::{approval_reply, committed_write_reply, organization_read_reply, person_call_reply};

use crate::{
    WorkspaceRuntime, organization_authority::SignInVerification,
    organization_authority_cache::StampStanding,
    person_approval_application::PersonApprovalApplication,
};
use central_link_protocol::{
    CentralLinkRpc, LinkCallRefusal, LinkFrame, TypedCallResult,
    person_link_rpc::{
        CreateOrganizationWorkspaceRpc, ListOrganizationMachinesRpc, ListOrganizationWorkspacesRpc,
        LookupOrganizationWorkspaceRpc, ReadOrganizationChangeRecordsRpc,
        RevokeOrganizationMachineEnrollmentRpc, SetMachineWorkspaceAllowanceRpc, WorkspaceBotRpc,
        WorkspaceCollaborationRpc,
    },
    session_lifecycle_rpc::AuthorizeSessionReattachmentRpc,
};
use central_person_link::{PersonFrame, PersonSocketAttachment, dispatch};
use central_storage::{AlarmUpdate, BatchOutcome, StatementBatch, StoreFailure};
use fleet_rpc::Envelope;
use fleet_runtime_ports::{CentralStore, WorkspaceStores};
use fleet_signin::{
    FleetPermission,
    authorization_floor_store::{
        organization_guard, person_guard, read_organization_floor, read_person_floor,
    },
    person_link_token_store::claim_person_link_token,
    person_proof::{OrganizationFloor, PersonClientType, PersonFloor, PersonRequestRefusal},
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
        if let PersonFrame::OwnerDecision {
            correlation,
            request,
        } = request
        {
            return self
                .handle_person_owner_decision(connection, correlation, request)
                .await;
        }
        if let PersonFrame::CreateSession {
            correlation,
            request,
        } = request
        {
            return self
                .handle_person_create_session(connection, correlation, request)
                .await;
        }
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
            PersonFrame::ProtocolViolation
            | PersonFrame::OwnerDecision { .. }
            | PersonFrame::CreateSession { .. } => PersonLinkReply::ProtocolViolation,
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
            PersonFrame::WorkspaceBot {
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
                    let command = workspace_model::workspace_bot_wire::WorkspaceBotCommand {
                        caller: workspace_model::workspace_collaboration_wire::CollaborationCaller::Person {
                            person_id: connection.person().clone(),
                        },
                        operation: request.body,
                    };
                    organization_read_reply::<WorkspaceBotRpc>(
                        correlation,
                        request.target,
                        self.execute_workspace_bot_held(command, Vec::new(), now)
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
                    let command = workspace_model::workspace_bot_wire::WorkspaceBotCommand {
                        caller: workspace_model::workspace_collaboration_wire::CollaborationCaller::Person {
                            person_id: connection.person().clone(),
                        },
                        operation: request.body,
                    };
                    let answer = self
                        .execute_workspace_bot_held(command, floor_guards, now)
                        .await
                        .map(Box::new);
                    drop(turn);
                    let _ = self.after_event().await;
                    committed_write_reply::<WorkspaceBotRpc>(correlation, request.target, answer)?
                }
            }
            frame @ (PersonFrame::WorkspaceMembership { .. }
            | PersonFrame::WorkspaceJoinRequest { .. }
            | PersonFrame::UpdateOrgWorkspaceSettings { .. }) => {
                return self
                    .handle_workspace_governance(connection, turn, frame, organization, person)
                    .await;
            }
            PersonFrame::AuthorizeSessionReattachment {
                correlation,
                request,
            } => {
                let now = self.execution.now()?;
                if !connection.is_current(now.timestamp_millis()) {
                    return Ok(PersonLinkReply::Reconnect);
                }
                let answer = self
                    .authorize_session_reattachment_on_person_link(
                        connection,
                        request.body,
                        now,
                        &organization,
                        &person,
                    )
                    .await;
                drop(turn);
                let _ = self.after_event().await;
                committed_write_reply::<AuthorizeSessionReattachmentRpc>(
                    correlation,
                    request.target,
                    answer,
                )?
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
}
