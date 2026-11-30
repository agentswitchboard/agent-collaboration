//! Helper formatting and seeding for session lookup, listing, and revocation on Durable Object SQLite.
use chrono::SecondsFormat;
use fleet_actor_identity::{
    BoundSessionRecord, BoundSessionState, ListSessionsPage, RecordedSessionCreator,
    SessionListError,
};
use fleet_identity_protocol::{CreateSessionKind, EnrollmentId};
use serde_json::{Value, json};
use sqlx_core::query::query;
use sqlx_durable_object::DoTransaction;
use workspace_ids::{CentralSessionId, MachineId};

use super::{FIXED_TIME, SessionCaseError};
use fleet_actor_identity::SessionLookupScope;

pub(super) fn bound_session_json(record: BoundSessionRecord) -> Value {
    let kind = match record.kind {
        CreateSessionKind::Ordinary {} => json!({ "kind": "ordinary" }),
        CreateSessionKind::Delegate { parent } => json!({
            "kind": "delegate",
            "parent": parent,
        }),
    };
    let creator = match record.creator {
        RecordedSessionCreator::Operator => json!({ "kind": "operator" }),
        RecordedSessionCreator::Session(session_id) => json!({
            "kind": "session",
            "sessionId": session_id,
        }),
    };
    let state = match record.state {
        BoundSessionState::Active {} => json!({ "state": "active" }),
        BoundSessionState::Ended { cause, at } => json!({
            "state": "ended",
            "cause": cause,
            "at": at.to_rfc3339_opts(SecondsFormat::Millis, true),
        }),
    };
    json!({
        "sessionId": record.session_id,
        "address": record.address,
        "enrollmentId": record.enrollment_id,
        "agentProgram": record.agent_program,
        "kind": kind,
        "creator": creator,
        "state": state,
        "boundAt": record.bound_at.to_rfc3339_opts(SecondsFormat::Millis, true),
    })
}

pub(super) fn list_page_json(result: Result<ListSessionsPage, SessionListError>) -> Value {
    match result {
        Ok(page) => json!({
            "result": "ok",
            "sessions": page.sessions.into_iter().map(bound_session_json).collect::<Vec<_>>(),
            "nextCursor": page.next_cursor,
        }),
        Err(SessionListError::WrongOrganization) => json!({ "result": "wrongOrganization" }),
        Err(SessionListError::CursorMismatch) => json!({ "result": "cursorMismatch" }),
        Err(SessionListError::InvalidCursor) => json!({ "result": "invalidCursor" }),
        Err(SessionListError::TimeOutOfRange) => json!({ "result": "timeOutOfRange" }),
        Err(SessionListError::Store(failure)) => json!({
            "result": "storeFailure",
            "message": failure.to_string(),
        }),
    }
}

pub(super) async fn add_machine(
    transaction: &DoTransaction,
    machine_id: &MachineId,
    enrollment_id: &EnrollmentId,
    request_id: &str,
) -> std::result::Result<(), SessionCaseError> {
    query("INSERT INTO login_machines (machine_id,label,state,enrollment_generation,created_at,updated_at) VALUES (?,'Extra machine','enrolled',1,?,?)")
        .bind(machine_id.as_str()).bind(FIXED_TIME).bind(FIXED_TIME)
        .execute(transaction).await?;
    query("INSERT INTO login_machine_approvals (approval_id,request_id,machine_id,label,allowed_workspaces,state,approved_by_person_id,permission_checked,base_generation,code_expires_at,machine_client_id,last_grant_at,created_at,updated_at) VALUES (?,?,?,'Extra machine','[]','enrolled','019ac1c0-0000-7000-8000-000000000004','machine:enroll',0,?,?,?,?,?)")
        .bind(enrollment_id.as_str()).bind(request_id).bind(machine_id.as_str())
        .bind(FIXED_TIME).bind(enrollment_id.as_str()).bind(FIXED_TIME)
        .bind(FIXED_TIME).bind(FIXED_TIME).execute(transaction).await?;
    Ok(())
}

pub(super) async fn seed_old_session(
    transaction: &DoTransaction,
    caller: &SessionLookupScope,
    session_id: &CentralSessionId,
    operation_id: &str,
    harness_session_id: &str,
    bound_at: &str,
    reserved_until: &str,
) -> std::result::Result<(), SessionCaseError> {
    query("INSERT INTO actor_identities (actor_id,actor_kind,created_at,updated_at) VALUES (?,'session',?,?)")
        .bind(session_id.as_str()).bind(bound_at).bind(bound_at)
        .execute(transaction).await?;
    query("INSERT INTO actor_sessions (actor_id,machine_id,enrollment_id,harness_session_id,create_operation_id,create_contents_digest,create_attempt,agent_program,session_kind,creator_kind,secret_hash,session_state,reserved_until,bound_at,created_at,updated_at) VALUES (?,?,?,?,?,'AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA',1,'codex','ordinary','operator','AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA','active',?,?,?,?)")
        .bind(session_id.as_str())
        .bind(caller.machine_id.as_str())
        .bind(caller.enrollment_id.as_str())
        .bind(harness_session_id)
        .bind(operation_id)
        .bind(reserved_until)
        .bind(bound_at)
        .bind(bound_at)
        .bind(bound_at)
        .execute(transaction).await?;
    Ok(())
}

pub(super) async fn seed_list_budget(
    transaction: &DoTransaction,
    caller: &SessionLookupScope,
    other_machine_id: &MachineId,
    other_enrollment_id: &EnrollmentId,
) -> std::result::Result<(), SessionCaseError> {
    add_machine(
        transaction,
        other_machine_id,
        other_enrollment_id,
        "019ac1c0-0000-7000-8000-000000000022",
    )
    .await?;
    query("WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM seq WHERE n < 10000) INSERT INTO actor_identities (actor_id,actor_kind,created_at,updated_at) SELECT printf('019bc1c0-0000-7000-8000-%012x', n),'session',?,? FROM seq")
        .bind(FIXED_TIME).bind(FIXED_TIME).execute(transaction).await?;
    query("WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM seq WHERE n < 1000) INSERT INTO actor_sessions (actor_id,machine_id,enrollment_id,harness_session_id,create_operation_id,create_contents_digest,create_attempt,agent_program,session_kind,creator_kind,secret_hash,session_state,reserved_until,bound_at,created_at,updated_at) SELECT printf('019bc1c0-0000-7000-8000-%012x', n),?,?,printf('ma-%d', n),printf('019cc1c0-0000-7000-8000-%012x', n),'AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA',1,'codex','ordinary','operator','AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA','active','2026-11-22T10:10:00.000Z',printf('2026-11-22T09:%02d:%02d.000Z', (n / 60) % 60, n % 60),?,? FROM seq")
        .bind(caller.machine_id.as_str()).bind(caller.enrollment_id.as_str())
        .bind(FIXED_TIME).bind(FIXED_TIME).execute(transaction).await?;
    query("WITH RECURSIVE seq(n) AS (SELECT 1001 UNION ALL SELECT n + 1 FROM seq WHERE n < 9500) INSERT INTO actor_sessions (actor_id,machine_id,enrollment_id,harness_session_id,create_operation_id,create_contents_digest,create_attempt,agent_program,session_kind,creator_kind,secret_hash,session_state,reserved_until,bound_at,created_at,updated_at) SELECT printf('019bc1c0-0000-7000-8000-%012x', n),?,?,printf('mb-%d', n),printf('019cc1c0-0000-7000-8000-%012x', n),'AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA',1,'claude','ordinary','operator','AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA','active',CASE WHEN n > 9400 THEN '2026-11-22T10:10:00.000Z' ELSE '2026-10-10T10:10:00.000Z' END,CASE WHEN n > 9400 THEN printf('2026-11-22T09:50:%02d.000Z', n % 60) ELSE '2026-10-10T10:00:00.000Z' END,?,? FROM seq")
        .bind(other_machine_id.as_str()).bind(other_enrollment_id.as_str())
        .bind(FIXED_TIME).bind(FIXED_TIME).execute(transaction).await?;
    query("WITH RECURSIVE seq(n) AS (SELECT 9501 UNION ALL SELECT n + 1 FROM seq WHERE n < 10000) INSERT INTO actor_sessions (actor_id,machine_id,enrollment_id,harness_session_id,create_operation_id,create_contents_digest,create_attempt,agent_program,session_kind,creator_kind,secret_hash,session_state,reserved_until,bound_at,created_at,updated_at) SELECT printf('019bc1c0-0000-7000-8000-%012x', n),?,?,NULL,printf('019cc1c0-0000-7000-8000-%012x', n),'AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA',1,'cursor','ordinary','operator','AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA','reserved','2026-11-22T10:10:00.000Z',NULL,?,? FROM seq")
        .bind(caller.machine_id.as_str()).bind(caller.enrollment_id.as_str())
        .bind(FIXED_TIME).bind(FIXED_TIME).execute(transaction).await?;
    query("UPDATE actor_sessions SET session_kind='delegate', creator_kind='session', creator_actor_id='019bc1c0-0000-7000-8000-000000000001' WHERE actor_id IN ('019bc1c0-0000-7000-8000-0000000003e0','019bc1c0-0000-7000-8000-0000000003e1','019bc1c0-0000-7000-8000-0000000003e2','019bc1c0-0000-7000-8000-0000000003e3','019bc1c0-0000-7000-8000-0000000003e4')")
        .execute(transaction).await?;
    query("INSERT INTO actor_delegates (actor_id,parent_actor_id,created_at,updated_at) SELECT actor_id,'019bc1c0-0000-7000-8000-000000000001',?,? FROM actor_sessions WHERE session_kind='delegate'")
        .bind(FIXED_TIME).bind(FIXED_TIME).execute(transaction).await?;
    Ok(())
}

pub(super) async fn drop_list_indexes(
    transaction: &DoTransaction,
) -> std::result::Result<(), SessionCaseError> {
    query("DROP INDEX actor_sessions_by_bound")
        .execute(transaction)
        .await?;
    query("DROP INDEX actor_sessions_by_machine_bound")
        .execute(transaction)
        .await?;
    Ok(())
}
