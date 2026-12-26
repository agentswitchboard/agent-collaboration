//! Owner-authorized Central session reattachment (D111 Option A).
//!
//! Two-step scoped handoff:
//! 1. `authorize_reattachment`: Organization Owner authorizes one single-use,
//!    generation-pinned, validity-bounded reattachment metadata record.
//! 2. `reattach`: Target machine claims that authorization in one applying
//!    transaction, verifying live enrollment, exact target address, workspace
//!    allowance, live Owner floor standing, expected generation, and lifetime
//!    address ownership before issuing a fresh replacement `SessionSecret`,
//!    advancing `attachment_generation`, and consuming the authorization.
use super::{
    SessionCallOutcome, SessionLookupScope, SessionSecretSource, SessionService,
    SessionServiceError,
};
use crate::session_repository::session_reattach_repository::{
    ReattachAuthState, StoredReattachAuth,
};
use crate::{SessionEvent, SessionReceipt, SessionState};
use central_engine_model::{Context, supported_time};
use fleet_identity_protocol::{
    AuthorizeSessionReattachment, AuthorizeSessionReattachmentRefusal,
    AuthorizeSessionReattachmentReply, OrganizationId, ReattachSession, ReattachSessionRefusal,
    ReattachSessionReply, ReattachmentAuthorizationId, UnixMillis,
};
use fleet_lent_transaction::OrganizationTransaction;
use fleet_machine_login::{
    SessionEnrollmentStatus, SessionWorkspaceStanding, link_authority::ValidatedMachineConnection,
    read_session_enrollment, read_session_workspace_standing,
};
use fleet_runtime_ports::workspace_decode_error::corrupt;
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, types::Type,
};
use workspace_ids::{CentralSessionId, MachineId, PersonId};

/// Verified inputs supplied by the signed person-link admission boundary.
#[derive(Clone, Debug)]
pub struct OwnerReattachAuthority {
    pub organization_id: OrganizationId,
    pub person_id: PersonId,
    pub organization_revision: i64,
    pub person_revision: i64,
    pub valid_until_ms: UnixMillis,
}

/// The machine-link reply plus the reattached Central session ID and its
/// prior attachment machine on commit, enabling post-commit destination push
/// publication and source-socket mail claim retirement.
pub struct AppliedSessionReattach {
    pub reply: ReattachSessionReply,
    pub reattached_session: Option<CentralSessionId>,
    pub previous_machine_id: Option<MachineId>,
}

impl<Transaction: OrganizationTransaction> SessionService<'_, Transaction>
where
    <Transaction::Database as Database>::Arguments: IntoArguments<Transaction::Database>,
    String: Type<Transaction::Database>
        + for<'q> Encode<'q, Transaction::Database>
        + for<'r> Decode<'r, Transaction::Database>,
    Option<String>: Type<Transaction::Database>
        + for<'q> Encode<'q, Transaction::Database>
        + for<'r> Decode<'r, Transaction::Database>,
    Option<i64>: Type<Transaction::Database> + for<'r> Decode<'r, Transaction::Database>,
    i64: Type<Transaction::Database>
        + for<'q> Encode<'q, Transaction::Database>
        + for<'r> Decode<'r, Transaction::Database>,
    for<'r> &'r str: ColumnIndex<<Transaction::Database as Database>::Row>,
{
    pub async fn authorize_reattachment(
        &mut self,
        owner: &OwnerReattachAuthority,
        request: AuthorizeSessionReattachment,
        context: &mut Context<'_>,
    ) -> Result<SessionCallOutcome<AuthorizeSessionReattachmentReply>, SessionServiceError> {
        use AuthorizeSessionReattachmentRefusal as Refusal;
        use AuthorizeSessionReattachmentReply as Reply;

        if self.repository.tx.organization_id() != &owner.organization_id {
            return Ok(SessionCallOutcome::Revoked);
        }
        if !supported_time(context.now) {
            return Err(SessionServiceError::TimeOutOfRange);
        }
        let refuse = |reason| Ok(SessionCallOutcome::Answered(Reply::Refused { reason }));

        if let Some(existing) = self
            .repository
            .reattach_auth_by_operation(&request.operation_id)
            .await?
        {
            // Live membership comes before any retained answer or conflict:
            // a replay needs the incarnation it was issued under, so a
            // remove and re-add (or a row from before 0028) needs a new
            // operation.
            let workspace = match self
                .repository
                .for_approval_chain(&existing.central_session_id)
                .await?
            {
                SessionState::Missing => {
                    return Err(corrupt(
                        "actor_session_reattachment_authorizations.central_session_id",
                    )
                    .into());
                }
                SessionState::Active(session)
                | SessionState::Closed { session, .. }
                | SessionState::Detached { session, .. }
                | SessionState::Ended { session, .. } => session.launch.workspace_id,
            };
            let current = self
                .repository
                .active_membership_generation(&workspace, &owner.person_id)
                .await?;
            // A caller outside the session's workspace learns nothing,
            // not even that this operation was used.
            if current.is_none() {
                return refuse(Refusal::SessionNotFound {});
            }
            if existing.authorized_by_person_id == owner.person_id
                && existing.authorized_membership_generation != current
            {
                return refuse(Refusal::NotPermitted {});
            }
            if existing.authorized_by_person_id == owner.person_id
                && existing.central_session_id == request.central_session_id
                && existing.target_machine_id == request.target_machine_id
                && existing.target_enrollment_id == request.target_enrollment_id
                && existing.target_agent_session_id == request.target_agent_session_id
                && existing.expected_attachment_generation == request.expected_attachment_generation
            {
                return Ok(SessionCallOutcome::Answered(Reply::Authorized {
                    authorization_id: existing.authorization_id,
                    central_session_id: existing.central_session_id,
                    target_machine_id: existing.target_machine_id,
                    target_enrollment_id: existing.target_enrollment_id,
                    target_agent_session_id: existing.target_agent_session_id,
                    expected_attachment_generation: existing.expected_attachment_generation,
                    valid_until_millis: existing.valid_until_ms,
                }));
            }
            return refuse(Refusal::OperationIdReused {});
        }

        let stored = self
            .repository
            .for_approval_chain(&request.central_session_id)
            .await?;
        let workspace = match &stored {
            SessionState::Missing => return refuse(Refusal::SessionNotFound {}),
            SessionState::Active(session)
            | SessionState::Closed { session, .. }
            | SessionState::Detached { session, .. }
            | SessionState::Ended { session, .. } => session.launch.workspace_id.clone(),
        };
        // Visibility comes before any session state (DA-R2, R5): the Owner
        // witnesses only inside a workspace they are an active member of,
        // and anyone else sees a hidden session exactly like a missing one,
        // ended or not. The authorization pins that membership incarnation.
        let Some(membership_generation) = self
            .repository
            .active_membership_generation(&workspace, &owner.person_id)
            .await?
        else {
            return refuse(Refusal::SessionNotFound {});
        };
        let session = match stored {
            SessionState::Ended { .. } => return refuse(Refusal::SessionEnded {}),
            SessionState::Active(session)
            | SessionState::Closed { session, .. }
            | SessionState::Detached { session, .. } => session,
            SessionState::Missing => return refuse(Refusal::SessionNotFound {}),
        };
        if session.attachment.generation != request.expected_attachment_generation {
            return refuse(Refusal::StaleAttachmentGeneration {
                current_generation: session.attachment.generation,
            });
        }

        if !self
            .repository
            .machine_exists(&request.target_machine_id)
            .await?
        {
            return refuse(Refusal::TargetMachineNotFound {});
        }
        if read_session_enrollment(
            self.repository.tx,
            &request.target_machine_id,
            &request.target_enrollment_id,
        )
        .await?
            != SessionEnrollmentStatus::Current
        {
            return refuse(Refusal::TargetEnrollmentNotActive {});
        }
        if read_session_workspace_standing(
            self.repository.tx,
            &request.target_machine_id,
            &session.launch.workspace_id,
        )
        .await?
            != SessionWorkspaceStanding::Allowed
        {
            return refuse(Refusal::WorkspaceNotAllowed {});
        }
        if let Some(claim_owner) = self
            .repository
            .address_claim_owner(&request.target_machine_id, &request.target_agent_session_id)
            .await?
            && claim_owner != request.central_session_id
        {
            return refuse(Refusal::AddressAlreadyClaimed {});
        }

        let authorization_id =
            ReattachmentAuthorizationId::try_from(context.ids.next_id().to_string())
                .map_err(|_| SessionServiceError::InvalidSessionId)?;
        let record = StoredReattachAuth {
            authorization_id: authorization_id.clone(),
            operation_id: request.operation_id,
            central_session_id: request.central_session_id.clone(),
            target_machine_id: request.target_machine_id.clone(),
            target_enrollment_id: request.target_enrollment_id.clone(),
            target_agent_session_id: request.target_agent_session_id.clone(),
            expected_attachment_generation: request.expected_attachment_generation,
            authorized_by_person_id: owner.person_id.clone(),
            organization_revision: owner.organization_revision,
            person_revision: owner.person_revision,
            valid_until_ms: owner.valid_until_ms,
            authorized_membership_generation: Some(membership_generation),
            state: ReattachAuthState::Issued,
            consumed_at: None,
        };
        self.repository
            .insert_reattach_auth(&record, context.now)
            .await?;

        Ok(SessionCallOutcome::Answered(Reply::Authorized {
            authorization_id,
            central_session_id: request.central_session_id,
            target_machine_id: request.target_machine_id,
            target_enrollment_id: request.target_enrollment_id,
            target_agent_session_id: request.target_agent_session_id,
            expected_attachment_generation: request.expected_attachment_generation,
            valid_until_millis: owner.valid_until_ms,
        }))
    }

    pub async fn reattach(
        &mut self,
        connection: &ValidatedMachineConnection,
        request: ReattachSession,
        context: &mut Context<'_>,
        secrets: &mut impl SessionSecretSource,
    ) -> Result<SessionCallOutcome<AppliedSessionReattach>, SessionServiceError> {
        use ReattachSessionRefusal as Refusal;
        use ReattachSessionReply as Reply;

        if self.repository.tx.organization_id() != connection.organization_id() {
            return Ok(SessionCallOutcome::Revoked);
        }
        let caller = SessionLookupScope {
            machine_id: connection.machine_id().clone(),
            enrollment_id: connection.enrollment_id().clone(),
        };
        if !self.is_current(&caller).await? {
            return Ok(SessionCallOutcome::Revoked);
        }
        if !supported_time(context.now) {
            return Err(SessionServiceError::TimeOutOfRange);
        }
        let refuse = |reason| {
            Ok(SessionCallOutcome::Answered(AppliedSessionReattach {
                reply: Reply::Refused { reason },
                reattached_session: None,
                previous_machine_id: None,
            }))
        };

        let Some(auth) = self
            .repository
            .reattach_auth_by_id(&request.authorization_id)
            .await?
        else {
            return refuse(Refusal::AuthorizationNotFound {});
        };
        if auth.target_machine_id != caller.machine_id
            || auth.target_enrollment_id != caller.enrollment_id
            || auth.target_agent_session_id != request.target_agent_session_id
        {
            return refuse(Refusal::TargetMismatch {});
        }
        if auth.state == ReattachAuthState::Consumed {
            return refuse(Refusal::AuthorizationAlreadyUsed {});
        }
        if context.now.timestamp_millis() >= auth.valid_until_ms.0 {
            return refuse(Refusal::AuthorizationExpired {});
        }
        if !self
            .repository
            .owner_floors_still_match(
                connection.organization_id(),
                &auth.authorized_by_person_id,
                auth.organization_revision,
                auth.person_revision,
            )
            .await?
        {
            return refuse(Refusal::OwnerStandingChanged {});
        }

        let prior = self
            .repository
            .for_approval_chain(&auth.central_session_id)
            .await?;
        let session = match &prior {
            SessionState::Missing => {
                return Err(corrupt(
                    "actor_session_reattachment_authorizations.central_session_id",
                )
                .into());
            }
            SessionState::Ended { .. } => return refuse(Refusal::SessionEnded {}),
            SessionState::Active(session)
            | SessionState::Closed { session, .. }
            | SessionState::Detached { session, .. } => session,
        };
        // The issuer must still be the same member: removal, even followed by
        // a re-add at a new incarnation, retires the authorization, and a row
        // without an incarnation never authorizes.
        let issuer_generation = self
            .repository
            .active_membership_generation(
                &session.launch.workspace_id,
                &auth.authorized_by_person_id,
            )
            .await?;
        if auth.authorized_membership_generation.is_none()
            || issuer_generation != auth.authorized_membership_generation
        {
            return refuse(Refusal::OwnerStandingChanged {});
        }
        let previous_machine_id = session.attachment.machine_id.clone();
        if session.attachment.generation != auth.expected_attachment_generation {
            return refuse(Refusal::StaleAttachmentGeneration {});
        }
        if read_session_workspace_standing(
            self.repository.tx,
            &caller.machine_id,
            &session.launch.workspace_id,
        )
        .await?
            != SessionWorkspaceStanding::Allowed
        {
            return refuse(Refusal::WorkspaceNotAllowed {});
        }
        let claim_owner = self
            .repository
            .address_claim_owner(&caller.machine_id, &request.target_agent_session_id)
            .await?;
        if let Some(existing_owner) = &claim_owner
            && existing_owner != &auth.central_session_id
        {
            return refuse(Refusal::AddressAlreadyClaimed {});
        }

        let enrollment_end = self.enrollment_end_of(&prior).await?;
        let candidate_secret = secrets.new_session_secret()?;
        let receipt = self
            .apply(
                prior,
                SessionEvent::Reattach {
                    target_machine_id: caller.machine_id.clone(),
                    target_enrollment_id: caller.enrollment_id.clone(),
                    target_agent_session_id: request.target_agent_session_id.clone(),
                    expected_generation: auth.expected_attachment_generation,
                    candidate_secret,
                },
                enrollment_end,
                context,
            )
            .await?;
        let SessionReceipt::Reattach(reply) = receipt else {
            return Err(corrupt("actor_machine_sessions.reattach_receipt").into());
        };
        if !matches!(reply, Reply::Reattached { .. }) {
            return Ok(SessionCallOutcome::Answered(AppliedSessionReattach {
                reply,
                reattached_session: None,
                previous_machine_id: None,
            }));
        }

        self.repository
            .consume_reattach_auth(&auth.authorization_id, context.now)
            .await?;
        if claim_owner.is_none() {
            let claim_id = context.ids.next_id().to_string();
            self.repository
                .insert_address_claim(
                    &claim_id,
                    &auth.central_session_id,
                    &caller.machine_id,
                    &request.target_agent_session_id,
                    context.now,
                )
                .await?;
        }
        Ok(SessionCallOutcome::Answered(AppliedSessionReattach {
            reply,
            reattached_session: Some(auth.central_session_id),
            previous_machine_id: Some(previous_machine_id),
        }))
    }
}
