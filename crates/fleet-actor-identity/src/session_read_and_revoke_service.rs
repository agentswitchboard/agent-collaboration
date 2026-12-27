//! Organization-scoped session lookup, paged listing, and owner revocation.
use std::collections::{BTreeMap, BTreeSet};

use central_engine_model::{Context, EngineTime, supported_time};
use central_storage::StoreFailure;
use fleet_identity_protocol::{
    DisplayStanding, EnrollmentId, OrganizationId, SessionRecipientStanding, SessionStandingRecord,
    UnreadableStanding,
};
use fleet_lent_transaction::OrganizationTransaction;
use fleet_machine_login::{
    SessionEnrollmentStatus, SessionWorkspaceStanding, read_session_enrollment,
    read_session_enrollments_batch, read_session_workspace_standings_batch,
};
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
            SessionReceipt::Close(_)
            | SessionReceipt::Reopen(_)
            | SessionReceipt::Register(_)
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
        let effective = stored.read_at(enrollment_ended_at);
        let allowed = match &effective {
            SessionState::Active(session) => self.may_use_workspace(session).await?,
            _ => false,
        };
        Ok(recipient_standing_for_state(effective, allowed))
    }

    /// Resolve the current attachment and effective standing together. Missing IDs have no record.
    pub async fn recipient_standings_by_ids(
        &mut self,
        ids: &[CentralSessionId],
    ) -> Result<BTreeMap<CentralSessionId, DisplayStanding<SessionStandingRecord>>, StoreFailure>
    {
        if ids.is_empty() {
            return Ok(BTreeMap::new());
        }
        let states = self.repository.by_central_ids(ids).await?;
        let enrollment_keys = states
            .values()
            .filter_map(|state| enrollment_key(state.as_ref().ok()?))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        let enrollments =
            read_session_enrollments_batch(self.repository.tx, &enrollment_keys).await?;
        let mut effective = BTreeMap::new();
        let mut workspace_keys = BTreeSet::new();
        for (id, state) in states {
            let state = state.and_then(|state| {
                let end = match enrollment_key(&state) {
                    Some(pair) => enrollment_end(
                        enrollments
                            .get(&pair)
                            .copied()
                            .ok_or(UnreadableStanding)??,
                    )
                    .map_err(|_| UnreadableStanding)?,
                    None => None,
                };
                Ok(state.read_at(end))
            });
            if let Ok(SessionState::Active(session)) = &state {
                workspace_keys.insert((
                    session.attachment.machine_id.clone(),
                    session.launch.workspace_id.clone(),
                ));
            }
            effective.insert(id, state);
        }
        let pairs = workspace_keys.into_iter().collect::<Vec<_>>();
        let workspaces = read_session_workspace_standings_batch(self.repository.tx, &pairs).await?;
        Ok(effective
            .into_iter()
            .map(|(id, state)| {
                let record = state.and_then(|state| {
                    let session = state.session().ok_or(UnreadableStanding)?;
                    let address = session.attachment.address();
                    let allowed = if let SessionState::Active(_) = state {
                        let pair = (
                            address.machine_id.clone(),
                            session.launch.workspace_id.clone(),
                        );
                        workspaces.get(&pair).copied().ok_or(UnreadableStanding)??
                            == SessionWorkspaceStanding::Allowed
                    } else {
                        false
                    };
                    let standing = recipient_standing_for_state(state, allowed);
                    Ok(SessionStandingRecord { address, standing })
                });
                (id, record)
            })
            .collect())
    }

    pub async fn workspace_for_remote_caller(
        &mut self,
        connection: &fleet_machine_login::link_authority::ValidatedMachineConnection,
        id: &CentralSessionId,
        presented: &fleet_identity_protocol::PresentedSessionSecret,
        context: &mut Context<'_>,
    ) -> Result<Option<workspace_ids::WorkspaceId>, StoreFailure> {
        let Ok(live) = self
            .checked_session(connection, id, presented, None)
            .await?
        else {
            return Ok(None);
        };
        let workspace = live.launch.workspace_id.clone();
        self.confirm_secret(live, context).await?;
        Ok(Some(workspace))
    }

    /// Unlike a display list, a recovery read accounts for every requested ID.
    pub async fn machine_session_control_states(
        &mut self,
        connection: &fleet_machine_login::link_authority::ValidatedMachineConnection,
        ids: &[CentralSessionId],
    ) -> Result<Vec<DisplayStanding<Option<RegisteredSessionRecord>>>, StoreFailure> {
        if self.repository.tx.organization_id() != connection.organization_id()
            || ids.is_empty()
            || ids.len() > usize::from(crate::MAX_SESSION_LIST_PAGE_SIZE)
            || !self
                .is_current(&super::SessionLookupScope {
                    machine_id: connection.machine_id().clone(),
                    enrollment_id: connection.enrollment_id().clone(),
                })
                .await?
        {
            return Err(StoreFailure::Unavailable);
        }
        let states = self.repository.by_central_ids(ids).await?;
        Ok(ids
            .iter()
            .map(|id| match states.get(id) {
                None => Ok(None),
                Some(Err(_)) => Err(UnreadableStanding),
                Some(Ok(state)) => Ok(RegisteredSessionRecord::from_effective_state(state.clone())
                    .filter(|row| {
                        &row.address.machine_id == connection.machine_id()
                            && &row.enrollment_id == connection.enrollment_id()
                            && !matches!(row.state, crate::RegisteredSessionState::Detached { .. })
                    })),
            })
            .collect())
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
        let (window_anchored_at, mut position) = match &request.cursor {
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
                    Some((
                        format_utc_millis(cursor.last_registered_at),
                        cursor.last_session_id.as_str().to_owned(),
                    )),
                )
            }
            None => (now, None),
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
        let mut enrollment_cache = BTreeMap::new();
        let mut skipped = fleet_runtime_ports::SkippedStoredRows::default();
        let mut sessions = Vec::with_capacity(page_len);
        let has_more = 'pages: loop {
            let rows = match (&request.scope, &position) {
                (
                    SessionListScope::Workspace {
                        workspace_id,
                        machine_id: None,
                    },
                    None,
                ) => {
                    self.repository
                        .list_workspace_first(workspace_id, &registered_since, fetch_limit)
                        .await?
                }
                (
                    SessionListScope::Workspace {
                        workspace_id,
                        machine_id: None,
                    },
                    Some((time, id)),
                ) => {
                    self.repository
                        .list_workspace_after(
                            workspace_id,
                            &registered_since,
                            time,
                            id,
                            fetch_limit,
                        )
                        .await?
                }
                (
                    SessionListScope::Workspace {
                        workspace_id,
                        machine_id: Some(machine),
                    },
                    None,
                ) => {
                    self.repository
                        .list_workspace_machine_first(
                            workspace_id,
                            machine,
                            &registered_since,
                            fetch_limit,
                        )
                        .await?
                }
                (
                    SessionListScope::Workspace {
                        workspace_id,
                        machine_id: Some(machine),
                    },
                    Some((time, id)),
                ) => {
                    self.repository
                        .list_workspace_machine_after(
                            workspace_id,
                            machine,
                            &registered_since,
                            time,
                            id,
                            fetch_limit,
                        )
                        .await?
                }
                (SessionListScope::Organization {}, None) => {
                    self.repository
                        .list_org_first(&registered_since, fetch_limit)
                        .await?
                }
                (SessionListScope::Organization {}, Some((time, id))) => {
                    self.repository
                        .list_org_after(&registered_since, time, id, fetch_limit)
                        .await?
                }
                (SessionListScope::Machine { machine_id }, None) => {
                    self.repository
                        .list_machine_first(machine_id, &registered_since, fetch_limit)
                        .await?
                }
                (SessionListScope::Machine { machine_id }, Some((time, id))) => {
                    self.repository
                        .list_machine_after(machine_id, &registered_since, time, id, fetch_limit)
                        .await?
                }
            };
            position = rows
                .last()
                .filter(|_| rows.len() == page_len + 1)
                .map(|row| (row.time.clone(), row.id.clone()));
            for row in rows {
                let id = row.id;
                let Some(state) = skipped.readable(&id, row.decoded)? else {
                    continue;
                };
                // The lookahead establishes a continuation without reading another enrollment.
                if sessions.len() == page_len {
                    break 'pages true;
                }
                let projected = self
                    .project_listed_session(state, &mut enrollment_cache)
                    .await;
                if let Some(record) = skipped.readable(&id, projected)? {
                    sessions.push(record);
                }
            }
            if position.is_none() {
                break false;
            }
        };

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
            skipped,
        })
    }

    async fn project_listed_session(
        &mut self,
        state: SessionState,
        enrollment_cache: &mut BTreeMap<(String, String), Option<EngineTime>>,
    ) -> Result<RegisteredSessionRecord, StoreFailure> {
        let enrollment_ended_at = match &state {
            SessionState::Active(session)
            | SessionState::Closed { session, .. }
            | SessionState::Detached { session, .. } => {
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
                return Err(corrupt("actor_machine_sessions.registered_at"));
            }
        };
        RegisteredSessionRecord::from_effective_state(state.read_at(enrollment_ended_at))
            .ok_or_else(|| corrupt("actor_machine_sessions.registered_at"))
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
            SessionState::Active(session)
            | SessionState::Closed { session, .. }
            | SessionState::Detached { session, .. } => {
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
        enrollment_end(
            read_session_enrollment(self.repository.tx, machine_id, enrollment_id).await?,
        )
    }
}

fn enrollment_key(state: &SessionState) -> Option<(MachineId, EnrollmentId)> {
    match state {
        SessionState::Active(session)
        | SessionState::Closed { session, .. }
        | SessionState::Detached { session, .. } => Some((
            session.attachment.machine_id.clone(),
            session.attachment.enrollment_id.clone(),
        )),
        SessionState::Missing | SessionState::Ended { .. } => None,
    }
}

fn enrollment_end(status: SessionEnrollmentStatus) -> Result<Option<EngineTime>, StoreFailure> {
    match status {
        SessionEnrollmentStatus::Current => Ok(None),
        SessionEnrollmentStatus::Ended { at_millis } => ended_at(at_millis).map(Some),
        SessionEnrollmentStatus::Unavailable => {
            Err(corrupt("actor_machine_sessions.enrollment_id"))
        }
    }
}

fn recipient_standing_for_state(state: SessionState, allowed: bool) -> SessionRecipientStanding {
    match state {
        SessionState::Missing => SessionRecipientStanding::Missing,
        SessionState::Detached { session, .. } => SessionRecipientStanding::Detached {
            session_id: session.launch.session_id,
        },
        SessionState::Ended { .. } => SessionRecipientStanding::Ended,
        SessionState::Closed { session, .. } => SessionRecipientStanding::Closed {
            session_id: session.launch.session_id,
        },
        SessionState::Active(session) if allowed => SessionRecipientStanding::Live {
            session_id: session.launch.session_id,
        },
        SessionState::Active(_) => SessionRecipientStanding::WorkspaceNotAllowed,
    }
}
