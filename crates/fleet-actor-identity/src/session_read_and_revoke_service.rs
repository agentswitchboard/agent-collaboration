//! Organization-scoped session lookup, paged listing, and owner revocation.
use std::collections::BTreeMap;

use central_engine_model::{Context, EngineTime, supported_time};
use central_storage::StoreFailure;
use fleet_identity_protocol::{EnrollmentId, OrganizationId, SessionRecipientStanding};
use fleet_lent_transaction::OrganizationTransaction;
use fleet_machine_login::{SessionEnrollmentStatus, read_session_enrollment};
use fleet_runtime_ports::{stored_values::format_utc_millis, workspace_decode_error::corrupt};
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, types::Type,
};
use workspace_ids::{CentralSessionId, MachineId, SessionRef};

use super::{SessionCallOutcome, SessionService, SessionServiceError, ended_at};
use crate::session_list::DEFAULT_SESSION_LIST_WINDOW_MILLIS;
use crate::{
    ListSessionsPage, ListSessionsRequest, RegisteredSessionRecord, RevokeSessionReply,
    RevokeSessionTarget, SessionEvent, SessionListCursor, SessionListError, SessionListMode,
    SessionListScope, SessionReceipt, SessionState,
};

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
    /// Owner revocation of one session inside the organization, by central ID
    /// or address (R7).
    pub async fn revoke(
        &mut self,
        organization_id: &OrganizationId,
        target: RevokeSessionTarget,
        context: &mut Context<'_>,
    ) -> Result<SessionCallOutcome<RevokeSessionReply>, SessionServiceError> {
        if self.repository.tx.organization_id() != organization_id {
            return Ok(SessionCallOutcome::Revoked);
        }
        let prior = match target {
            RevokeSessionTarget::CentralId { session_id } => {
                self.repository.for_approval_chain(&session_id).await?
            }
            RevokeSessionTarget::Address { address } => {
                self.repository
                    .by_address(&address.machine_id, &address.session_id)
                    .await?
            }
        };
        let enrollment_ended_at = self.enrollment_end_of(&prior).await?;
        let receipt = self
            .apply(prior, SessionEvent::Revoke, enrollment_ended_at, context)
            .await?;
        match receipt {
            SessionReceipt::Revoke(reply) => Ok(SessionCallOutcome::Answered(reply)),
            SessionReceipt::Register(_)
            | SessionReceipt::SecretConfirmed
            | SessionReceipt::Reattach(_)
            | SessionReceipt::End(_) => {
                Err(corrupt("actor_machine_sessions.revoke_receipt").into())
            }
        }
    }

    /// Look up a registered session by central ID inside the organization
    /// (R4, R14), active or ended.
    pub async fn lookup_registered_session_by_id(
        &mut self,
        organization_id: &OrganizationId,
        session_id: &CentralSessionId,
    ) -> Result<Option<RegisteredSessionRecord>, StoreFailure> {
        if self.repository.tx.organization_id() != organization_id {
            return Ok(None);
        }
        let stored = self.repository.for_approval_chain(session_id).await?;
        self.project_registered_session(stored).await
    }

    /// Look up a registered session by its immutable address inside the
    /// organization (R4, R14), active or ended.
    pub async fn lookup_registered_session_by_address(
        &mut self,
        organization_id: &OrganizationId,
        address: &SessionRef,
    ) -> Result<Option<RegisteredSessionRecord>, StoreFailure> {
        if self.repository.tx.organization_id() != organization_id {
            return Ok(None);
        }
        let stored = self
            .repository
            .by_address(&address.machine_id, &address.session_id)
            .await?;
        self.project_registered_session(stored).await
    }

    /// The write owner keeps this decision ordered against session and
    /// enrollment endings until its new addressed effect is committed.
    pub async fn recipient_standing(
        &mut self,
        address: &SessionRef,
    ) -> Result<SessionRecipientStanding, StoreFailure> {
        let stored = self
            .repository
            .by_address(&address.machine_id, &address.session_id)
            .await?;
        let enrollment_ended_at = self.enrollment_end_of(&stored).await?;
        Ok(match stored.read_at(enrollment_ended_at) {
            SessionState::Missing => SessionRecipientStanding::Missing,
            SessionState::Detached { session, .. } => SessionRecipientStanding::Detached {
                session_id: session.launch.session_id,
            },
            SessionState::Ended { .. } => SessionRecipientStanding::Ended,
            SessionState::Active(session) if self.may_use_workspace(&session).await? => {
                SessionRecipientStanding::Live {
                    session_id: session.launch.session_id,
                }
            }
            SessionState::Active(_) => SessionRecipientStanding::WorkspaceNotAllowed,
        })
    }

    /// List registered sessions newest first with cursor pagination (R8, R14).
    pub async fn list_sessions(
        &mut self,
        organization_id: &OrganizationId,
        request: ListSessionsRequest,
        now: EngineTime,
    ) -> Result<ListSessionsPage, SessionListError> {
        if self.repository.tx.organization_id() != organization_id {
            return Err(SessionListError::WrongOrganization);
        }
        if !supported_time(now) {
            return Err(SessionListError::TimeOutOfRange);
        }
        let (window_anchored_at, cursor_registered_at, cursor_session_id) = match &request.cursor {
            Some(cursor) => {
                if cursor.scope != request.scope || cursor.mode != request.mode {
                    return Err(SessionListError::CursorMismatch);
                }
                if !supported_time(cursor.window_anchored_at)
                    || !supported_time(cursor.last_registered_at)
                {
                    return Err(SessionListError::InvalidCursor);
                }
                (
                    cursor.window_anchored_at,
                    Some(format_utc_millis(cursor.last_registered_at)),
                    Some(cursor.last_session_id.clone()),
                )
            }
            None => (now, None, None),
        };
        let registered_since = match request.mode {
            SessionListMode::All => String::new(),
            SessionListMode::LastThirtyDays => {
                let cutoff = window_anchored_at
                    .timestamp_millis()
                    .checked_sub(DEFAULT_SESSION_LIST_WINDOW_MILLIS)
                    .and_then(EngineTime::from_timestamp_millis)
                    .filter(|time| supported_time(*time))
                    .ok_or(SessionListError::TimeOutOfRange)?;
                format_utc_millis(cutoff)
            }
        };
        let page_len = usize::from(request.page_size.get());
        let fetch_limit = i64::from(request.page_size.get()) + 1;
        let mut stored_rows = match (&request.scope, cursor_registered_at, cursor_session_id) {
            (SessionListScope::Organization {}, None, None) => {
                self.repository
                    .list_org_first(&registered_since, fetch_limit)
                    .await?
            }
            (
                SessionListScope::Organization {},
                Some(ref last_registered_at),
                Some(ref last_session_id),
            ) => {
                self.repository
                    .list_org_after(
                        &registered_since,
                        last_registered_at,
                        last_session_id,
                        fetch_limit,
                    )
                    .await?
            }
            (SessionListScope::Machine { machine_id }, None, None) => {
                self.repository
                    .list_machine_first(machine_id, &registered_since, fetch_limit)
                    .await?
            }
            (
                SessionListScope::Machine { machine_id },
                Some(ref last_registered_at),
                Some(ref last_session_id),
            ) => {
                self.repository
                    .list_machine_after(
                        machine_id,
                        &registered_since,
                        last_registered_at,
                        last_session_id,
                        fetch_limit,
                    )
                    .await?
            }
            _ => return Err(SessionListError::InvalidCursor),
        };

        let has_more = stored_rows.len() > page_len;
        stored_rows.truncate(page_len);

        let mut enrollment_cache: BTreeMap<(String, String), Option<EngineTime>> = BTreeMap::new();
        let mut sessions = Vec::with_capacity(stored_rows.len());
        for state in stored_rows {
            let enrollment_ended_at = match &state {
                SessionState::Active(session) | SessionState::Detached { session, .. } => {
                    let machine_id = &session.attachment.machine_id;
                    let enrollment_id = &session.attachment.enrollment_id;
                    let key = (
                        machine_id.as_str().to_owned(),
                        enrollment_id.as_str().to_owned(),
                    );
                    if let Some(cached) = enrollment_cache.get(&key) {
                        *cached
                    } else {
                        let ended_at = self.enrollment_ended_at(machine_id, enrollment_id).await?;
                        enrollment_cache.insert(key, ended_at);
                        ended_at
                    }
                }
                SessionState::Ended { .. } => None,
                SessionState::Missing => {
                    return Err(corrupt("actor_machine_sessions.registered_at").into());
                }
            };
            let record =
                RegisteredSessionRecord::from_effective_state(state.read_at(enrollment_ended_at))
                    .ok_or_else(|| corrupt("actor_machine_sessions.registered_at"))?;
            sessions.push(record);
        }

        let next_cursor = has_more
            .then(|| {
                sessions.last().map(|last| SessionListCursor {
                    scope: request.scope,
                    mode: request.mode,
                    window_anchored_at,
                    last_registered_at: last.registered_at,
                    last_session_id: last.session_id.clone(),
                })
            })
            .flatten();

        Ok(ListSessionsPage {
            sessions,
            next_cursor,
        })
    }

    async fn project_registered_session(
        &mut self,
        stored: SessionState,
    ) -> Result<Option<RegisteredSessionRecord>, StoreFailure> {
        let enrollment_ended_at = self.enrollment_end_of(&stored).await?;
        Ok(RegisteredSessionRecord::from_effective_state(
            stored.read_at(enrollment_ended_at),
        ))
    }

    pub(super) async fn enrollment_end_of(
        &mut self,
        state: &SessionState,
    ) -> Result<Option<EngineTime>, StoreFailure> {
        match state {
            SessionState::Active(session) | SessionState::Detached { session, .. } => {
                self.enrollment_ended_at(
                    &session.attachment.machine_id,
                    &session.attachment.enrollment_id,
                )
                .await
            }
            SessionState::Missing | SessionState::Ended { .. } => Ok(None),
        }
    }

    async fn enrollment_ended_at(
        &mut self,
        machine_id: &MachineId,
        enrollment_id: &EnrollmentId,
    ) -> Result<Option<EngineTime>, StoreFailure> {
        match read_session_enrollment(self.repository.tx, machine_id, enrollment_id).await? {
            SessionEnrollmentStatus::Current => Ok(None),
            SessionEnrollmentStatus::Ended { at_millis } => ended_at(at_millis).map(Some),
            SessionEnrollmentStatus::Unavailable => {
                Err(corrupt("actor_machine_sessions.enrollment_id"))
            }
        }
    }
}
