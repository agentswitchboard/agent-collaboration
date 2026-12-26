//! Apply signed person-link authority to the owning organization's live floors.

mod board_calls;
mod board_inbox;
mod board_post;
mod board_reads;
mod board_reply_budget;
mod board_seated_actors;
mod change_record_projection;
mod engine_repair;
mod frame_turns;
mod machine_management;
mod machine_revocation;
mod mcp_person_calls;
mod organization_workspaces;
mod owner_decision;
mod person_session_list;
mod replies;
mod session_create;
mod session_reattachment;
mod ticket_signing_keys;
mod workspace_content;
mod workspace_governance;

use replies::{approval_reply, committed_write_reply, organization_read_reply, person_call_reply};

use crate::person_event::PersonEvent;
use crate::{
    WorkspaceRuntime, organization_authority::SignInVerification,
    organization_authority_cache::StampStanding,
    person_approval_application::PersonApprovalApplication,
};
use central_link_protocol::{
    LinkCallRefusal, LinkFrame, TypedCallResult,
    mcp_control_plane_rpc::McpPersonOp,
    person_link_rpc::{
        CreateOrganizationWorkspaceRpc, EngineRepairRpc, IssueMachineCapabilityTicketRpc,
        ListOrganizationMachinesRpc, ListOrganizationWorkspacesRpc, ListPersonSessionsRpc,
        LookupOrganizationWorkspaceRpc, ReadOrganizationChangeRecordsRpc,
        RevokeOrganizationMachineEnrollmentRpc, SetMachineWorkspaceAllowanceRpc,
    },
    session_lifecycle_rpc::AuthorizeSessionReattachmentRpc,
};
use central_person_link::{
    PersonFrame, PersonSocketAttachment, UNSUPPORTED_PERSON_FRAME, dispatch,
};
use central_storage::{AlarmUpdate, BatchOutcome, StatementBatch, StoreFailure};
use fleet_runtime_ports::{CentralStore, WorkspaceStores};
use fleet_signin::{
    authorization_floor_store::{read_organization_floor, read_person_floor},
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
    /// Close the socket with `reason`: the frame is one central will not serve.
    ProtocolViolation {
        reason: &'static str,
    },
    /// The daemon asked for a ticket authority sync session: the host registers the session's
    /// wake, then opens it (`sessions/DEL-23`).
    OpenTicketAuthority {
        sync_id: workspace_ids::TicketAuthoritySyncId,
        scope: crate::ticket_authority_feed::TicketAuthorityScope,
    },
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
        self.stored_person_link_floors(organization, person_id)
            .await
    }

    /// The floors from stored rows and the cached stamp standing only. It never
    /// reaches the issuer, so it may run under the central turn; a stamp that
    /// still needs checking reads as unavailable.
    async fn stored_person_link_floors(
        &self,
        organization: &fleet_identity_protocol::OrganizationId,
        person_id: &workspace_ids::PersonId,
    ) -> Result<PersonLinkFloors, StoreFailure> {
        if organization != self.execution.organization() {
            return Ok(PersonLinkFloors::PersonRefused);
        }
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
        self.prepare_signin_authority().await?;
        self.current_stored_person_link_floors(attachment).await
    }

    /// `current_person_link_floors` without issuer I/O, for a caller that
    /// prepared the stamp standing before taking the central turn.
    async fn current_stored_person_link_floors(
        &self,
        attachment: &PersonSocketAttachment,
    ) -> Result<Option<(OrganizationFloor, PersonFloor)>, StoreFailure> {
        if !attachment.is_current(self.execution.clock().now().unix_millis()) {
            return Ok(None);
        }
        // A registered socket is stale unless central can still admit it now.
        Ok(
            match self
                .stored_person_link_floors(attachment.organization(), attachment.person())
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
    ) -> fleet_engine::Answer<Result<PersonLinkReply, StoreFailure>> {
        let mut completed = PersonEvent::default();
        let answer = self
            .apply_person_link_text(connection, text, &mut completed)
            .await;
        let after_reply = if completed.committed {
            self.prepare_after_reply()
                .await
                .map(|work| work.with_turns(completed.turns))
        } else {
            None
        };
        fleet_engine::Answer {
            answer,
            after_reply,
        }
    }

    async fn apply_person_link_text(
        &self,
        connection: &PersonSocketAttachment,
        text: &str,
        completed: &mut PersonEvent,
    ) -> Result<PersonLinkReply, StoreFailure> {
        let request = dispatch(connection, text);
        if let PersonFrame::OwnerDecision {
            correlation,
            request,
        } = request
        {
            return self
                .handle_person_owner_decision(completed, connection, correlation, request)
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
        if let PersonFrame::OrganizationTicketSigningKeys {
            correlation,
            request,
        } = request
        {
            return self
                .handle_owner_keys(connection, correlation, request)
                .await;
        }
        if let PersonFrame::IssueMachineCapabilityTicket {
            correlation,
            request,
        } = request
        {
            return self
                .handle_ticket_issuance(connection, correlation, request)
                .await;
        }
        if let PersonFrame::SubscribeTicketAuthority(subscribe) = request {
            return Ok(PersonLinkReply::OpenTicketAuthority {
                sync_id: subscribe.sync_id,
                scope: crate::ticket_authority_feed::TicketAuthorityScope::PersonOnMachine {
                    person: connection.person().clone(),
                    machine: subscribe.target_machine_id,
                },
            });
        }
        if let PersonFrame::McpPerson {
            correlation,
            request,
        } = request
        {
            return self
                .handle_mcp_person(completed, connection, correlation, request)
                .await;
        }
        // A Board post takes its workspace's turn before the central turn, so
        // every Board call chooses its own turns.
        if let PersonFrame::Board { correlation, call } = request {
            return self
                .handle_person_board(completed, connection, correlation, call)
                .await;
        }
        // The answer is fixed and reads nothing, so it needs no standing: settling
        // a cold stamp could fetch issuer keys and hide what the caller must send.
        if let PersonFrame::ProtocolViolation { reason } = request
            && reason == McpPersonOp::MISSING_CONNECT_GRANT
        {
            if !connection.is_current(self.execution.now()?.timestamp_millis()) {
                return Ok(PersonLinkReply::Reconnect);
            }
            return Ok(PersonLinkReply::ProtocolViolation { reason });
        }
        #[cfg(feature = "test-support")]
        if matches!(&request, PersonFrame::Approval { .. }) {
            self.execution
                .pause_points()
                .reached_central(fleet_runtime::PausePoint::BeforePersonApprovalTurn)
                .await;
        }
        let turn = if frame_turns::person_frame_needs_central_turn(&request) {
            Some(
                self.execution
                    .take_central_turn()
                    .await
                    .before_reply(&completed.turns),
            )
        } else {
            None
        };
        let Some((organization, person)) = self.current_person_link_floors(connection).await?
        else {
            return Ok(PersonLinkReply::Reconnect);
        };
        Ok(match request {
            frame @ (PersonFrame::ListMachineHarnessSnapshots { .. }
            | PersonFrame::SetMachineProfilePolicy { .. }
            | PersonFrame::MachineOnboarding { .. }
            | PersonFrame::ReadWorkspaceHarnessUsage { .. }
            | PersonFrame::WorkspaceExtensions { .. }) => {
                let caller = crate::GovernanceCaller::from_person_link(
                    connection,
                    self.execution.now()?.timestamp_millis(),
                    organization,
                    person,
                );
                let service = crate::harness_accounts::HarnessAccounts::new(self);
                let (correlation, answer) = Box::pin(service.handle_harness_person(
                    &caller,
                    frame,
                    turn.ok_or(StoreFailure::Unavailable)?,
                ))
                .await?;
                if self
                    .current_stored_person_link_floors(connection)
                    .await?
                    .is_none()
                {
                    return Ok(PersonLinkReply::Reconnect);
                }
                person_call_reply(correlation, answer)
            }
            PersonFrame::Reply(frames) => PersonLinkReply::Frames(frames),
            PersonFrame::ProtocolViolation { reason } => {
                PersonLinkReply::ProtocolViolation { reason }
            }
            PersonFrame::OwnerDecision { .. }
            | PersonFrame::CreateSession { .. }
            | PersonFrame::OrganizationTicketSigningKeys { .. }
            | PersonFrame::IssueMachineCapabilityTicket { .. }
            | PersonFrame::SubscribeTicketAuthority(_)
            | PersonFrame::McpPerson { .. }
            | PersonFrame::Board { .. } => PersonLinkReply::ProtocolViolation {
                reason: UNSUPPORTED_PERSON_FRAME,
            },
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
                completed.committed = true;
                // A create whose batch committed before its answer was lost is
                // not refused: the same operation reads the stored outcome.
                committed_write_reply::<CreateOrganizationWorkspaceRpc>(
                    correlation,
                    request.target,
                    answer,
                )?
            }
            PersonFrame::EngineRepair {
                correlation,
                request,
            } if request.body.is_read() => organization_read_reply::<EngineRepairRpc>(
                correlation,
                request.target,
                self.read_engine_repair_on_person_link(connection, request.body)
                    .await,
            ),
            PersonFrame::EngineRepair {
                correlation,
                request,
            } => {
                let now = self.execution.now()?;
                if !connection.is_current(now.timestamp_millis()) {
                    return Ok(PersonLinkReply::Reconnect);
                }
                let answer = self
                    .mutate_engine_repair_on_person_link(
                        connection,
                        request.body,
                        now,
                        &organization,
                        &person,
                    )
                    .await;
                drop(turn);
                completed.committed = true;
                committed_write_reply::<EngineRepairRpc>(correlation, request.target, answer)?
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
                completed.committed = true;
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
                completed.committed = true;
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
                self.read_machine_page_on_person_link(connection, request.body)
                    .await,
            ),
            PersonFrame::ListWorkspaces {
                correlation,
                request,
            } => organization_read_reply::<ListOrganizationWorkspacesRpc>(
                correlation,
                request.target,
                self.read_person_workspace_page(connection, request.body)
                    .await,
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
            PersonFrame::ListSessions {
                correlation,
                request,
            } => {
                let page = self
                    .read_person_session_page(
                        connection,
                        request.body,
                        &correlation,
                        &request.target,
                    )
                    .await;
                organization_read_reply::<ListPersonSessionsRpc>(correlation, request.target, page)
            }
            PersonFrame::ReadChangeRecords {
                correlation,
                request,
            } => organization_read_reply::<ReadOrganizationChangeRecordsRpc>(
                correlation,
                request.target,
                self.read_change_records_on_person_link(connection, request.body)
                    .await,
            ),
            frame @ (PersonFrame::WorkspaceCollaboration { .. }
            | PersonFrame::WorkspaceBot { .. }) => {
                return self
                    .handle_workspace_content(
                        completed,
                        connection,
                        turn,
                        frame,
                        organization,
                        person,
                    )
                    .await;
            }
            frame @ (PersonFrame::WorkspaceMembership { .. }
            | PersonFrame::WorkspaceJoinRequest { .. }
            | PersonFrame::UpdateOrgWorkspaceSettings { .. }
            | PersonFrame::PersonSessionApproval { .. }) => {
                return self
                    .handle_workspace_governance(
                        completed,
                        connection,
                        turn,
                        frame,
                        organization,
                        person,
                    )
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
                completed.committed = true;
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
                completed.committed = true;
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

    /// Decides the ticket's grants from the current floors and scopes, then signs it.
    async fn handle_ticket_issuance(
        &self,
        connection: &PersonSocketAttachment,
        correlation: central_link_protocol::CorrelationId,
        request: fleet_rpc::Envelope<
            fleet_identity_protocol::OrganizationId,
            central_link_protocol::person_link_rpc::IssueMachineCapabilityTicket,
        >,
    ) -> Result<PersonLinkReply, StoreFailure> {
        if connection.client_type() == central_person_link::PersonClientType::TuiGateway
            && connection.target_machine_id() != Some(&request.body.machine_id)
        {
            return Ok(person_call_reply(
                correlation,
                TypedCallResult::Refused {
                    reason: LinkCallRefusal::NotPermitted,
                },
            ));
        }
        if self.current_person_link_floors(connection).await?.is_none() {
            return Ok(PersonLinkReply::Reconnect);
        }
        let decided = self
            .decide_ticket_on_person_link(connection, &request.body)
            .await;
        let answer = match decided {
            Ok(decided) => Ok(decided.issue().await),
            Err(failure) => Err(failure),
        };
        Ok(organization_read_reply::<IssueMachineCapabilityTicketRpc>(
            correlation,
            request.target,
            answer,
        ))
    }
}

#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
#[path = "person_link_admission_test.rs"]
mod tests;
