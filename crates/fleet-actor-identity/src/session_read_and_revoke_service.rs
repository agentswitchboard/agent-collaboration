//! Organization-scoped session lookup, paged listing, and owner revocation.
use std::collections::BTreeMap;

use central_engine_model::{Context, EngineTime, supported_time};
use central_storage::StoreFailure;
use fleet_identity_protocol::{EnrollmentId, OrganizationId};
use fleet_lent_transaction::OrganizationTransaction;
use fleet_machine_login::{SessionEnrollmentStatus, read_session_enrollment};
use fleet_runtime_ports::{stored_values::format_utc_millis, workspace_decode_error::corrupt};
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, types::Type,
};
use workspace_ids::{CentralSessionId, MachineId, SessionRef};

use super::{SessionCallOutcome, SessionService, SessionServiceError};
use crate::session_list::DEFAULT_SESSION_LIST_WINDOW_MILLIS;
use crate::{
    BoundSessionRecord, ListSessionsPage, ListSessionsRequest, RevokeSessionReply,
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
    /// Owner revocation of one session inside the organization, by central ID or bound address (R7).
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
        let enrollment_ended_at = match &prior {
            SessionState::Reserved(reserved) => {
                self.enrollment_ended_at(
                    &reserved.reservation.machine_id,
                    &reserved.reservation.enrollment_id,
                )
                .await?
            }
            SessionState::Active(bound) => {
                self.enrollment_ended_at(
                    &bound.reserved.reservation.machine_id,
                    &bound.reserved.reservation.enrollment_id,
                )
                .await?
            }
            SessionState::Missing | SessionState::Abandoned { .. } | SessionState::Ended { .. } => {
                None
            }
        };
        let receipt = self
            .apply(prior, SessionEvent::Revoke, enrollment_ended_at, context)
            .await?;
        match receipt {
            SessionReceipt::Revoke(reply) => Ok(SessionCallOutcome::Answered(reply)),
            SessionReceipt::Create(_) | SessionReceipt::Bind(_) | SessionReceipt::End(_) => {
                Err(corrupt("actor_sessions.revoke_receipt").into())
            }
        }
    }

    /// Look up a bound session by central ID inside the organization (R4, R14, R16).
    /// Returns both Active and Ended sessions; Reserved and Abandoned return None.
    pub async fn lookup_bound_session_by_id(
        &mut self,
        organization_id: &OrganizationId,
        session_id: &CentralSessionId,
        now: EngineTime,
    ) -> Result<Option<BoundSessionRecord>, StoreFailure> {
        if self.repository.tx.organization_id() != organization_id {
            return Ok(None);
        }
        let stored = self.repository.for_approval_chain(session_id).await?;
        self.project_bound_session(stored, now).await
    }

    /// Look up a bound session by its immutable address inside the organization (R4, R14, R16).
    /// Returns both Active and Ended sessions; Reserved and Abandoned return None.
    pub async fn lookup_bound_session_by_address(
        &mut self,
        organization_id: &OrganizationId,
        address: &SessionRef,
        now: EngineTime,
    ) -> Result<Option<BoundSessionRecord>, StoreFailure> {
        if self.repository.tx.organization_id() != organization_id {
            return Ok(None);
        }
        let stored = self
            .repository
            .by_address(&address.machine_id, &address.session_id)
            .await?;
        self.project_bound_session(stored, now).await
    }

    /// List bound sessions in newest-bound-first order with cursor pagination (R8, R14, R16).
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
        let (window_anchored_at, cursor_bound_at, cursor_session_id) = match &request.cursor {
            Some(cursor) => {
                if cursor.scope != request.scope || cursor.mode != request.mode {
                    return Err(SessionListError::CursorMismatch);
                }
                if !supported_time(cursor.window_anchored_at)
                    || !supported_time(cursor.last_bound_at)
                {
                    return Err(SessionListError::InvalidCursor);
                }
                (
                    cursor.window_anchored_at,
                    Some(format_utc_millis(cursor.last_bound_at)),
                    Some(cursor.last_session_id.clone()),
                )
            }
            None => (now, None, None),
        };
        let bound_since = match request.mode {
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
        let mut stored_rows = match (&request.scope, cursor_bound_at, cursor_session_id) {
            (SessionListScope::Organization {}, None, None) => {
                self.repository
                    .list_org_first(&bound_since, fetch_limit)
                    .await?
            }
            (
                SessionListScope::Organization {},
                Some(ref last_bound_at),
                Some(ref last_session_id),
            ) => {
                self.repository
                    .list_org_after(&bound_since, last_bound_at, last_session_id, fetch_limit)
                    .await?
            }
            (SessionListScope::Machine { machine_id }, None, None) => {
                self.repository
                    .list_machine_first(machine_id, &bound_since, fetch_limit)
                    .await?
            }
            (
                SessionListScope::Machine { machine_id },
                Some(ref last_bound_at),
                Some(ref last_session_id),
            ) => {
                self.repository
                    .list_machine_after(
                        machine_id,
                        &bound_since,
                        last_bound_at,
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
                SessionState::Active(bound) => {
                    let machine_id = &bound.reserved.reservation.machine_id;
                    let enrollment_id = &bound.reserved.reservation.enrollment_id;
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
                SessionState::Missing
                | SessionState::Reserved(_)
                | SessionState::Abandoned { .. } => {
                    return Err(corrupt("actor_sessions.bound_at").into());
                }
            };
            let effective = state.read_at(now, enrollment_ended_at);
            let record = BoundSessionRecord::from_effective_state(effective)
                .ok_or_else(|| corrupt("actor_sessions.bound_at"))?;
            sessions.push(record);
        }

        let next_cursor = has_more
            .then(|| {
                sessions.last().map(|last| SessionListCursor {
                    scope: request.scope,
                    mode: request.mode,
                    window_anchored_at,
                    last_bound_at: last.bound_at,
                    last_session_id: last.session_id.clone(),
                })
            })
            .flatten();

        Ok(ListSessionsPage {
            sessions,
            next_cursor,
        })
    }

    async fn project_bound_session(
        &mut self,
        stored: SessionState,
        now: EngineTime,
    ) -> Result<Option<BoundSessionRecord>, StoreFailure> {
        let enrollment_ended_at = match &stored {
            SessionState::Active(bound) => {
                self.enrollment_ended_at(
                    &bound.reserved.reservation.machine_id,
                    &bound.reserved.reservation.enrollment_id,
                )
                .await?
            }
            SessionState::Ended { .. } => None,
            SessionState::Missing | SessionState::Reserved(_) | SessionState::Abandoned { .. } => {
                return Ok(None);
            }
        };
        Ok(BoundSessionRecord::from_effective_state(
            stored.read_at(now, enrollment_ended_at),
        ))
    }

    async fn enrollment_ended_at(
        &mut self,
        machine_id: &MachineId,
        enrollment_id: &EnrollmentId,
    ) -> Result<Option<EngineTime>, StoreFailure> {
        match read_session_enrollment(self.repository.tx, machine_id, enrollment_id).await? {
            SessionEnrollmentStatus::Current => Ok(None),
            SessionEnrollmentStatus::Ended { at_millis } => {
                EngineTime::from_timestamp_millis(at_millis)
                    .filter(|time| supported_time(*time))
                    .map(Some)
                    .ok_or_else(|| corrupt("actor_sessions.enrollment_end"))
            }
            SessionEnrollmentStatus::Unavailable => Err(corrupt("actor_sessions.enrollment_id")),
        }
    }
}
