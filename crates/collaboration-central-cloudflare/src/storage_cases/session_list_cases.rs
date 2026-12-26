//! Formatting and seeding for session lookup, listing, and revocation on Durable Object SQLite.
use chrono::SecondsFormat;
use fleet_actor_identity::{
    ListSessionsPage, RecordedSessionCreator, RegisteredSessionRecord, RegisteredSessionState,
    SessionListError, SessionLookupScope,
};
use fleet_identity_protocol::{EnrollmentId, SessionKind};
use serde_json::{Value, json};
use sqlx_core::query::query;
use sqlx_durable_object::{Do, DoTransaction};
use workspace_ids::{CentralSessionId, MachineId, SessionId};

use super::{FIXED_TIME, FIXTURE_WORKSPACE, SessionCaseError};

const UNUSED_SECRET_HASH: &str =
    "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

pub(super) fn registered_session_json(record: RegisteredSessionRecord) -> Value {
    let kind = match record.kind {
        SessionKind::Ordinary {} => json!({ "kind": "ordinary" }),
        SessionKind::Delegate { parent } => json!({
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
        RecordedSessionCreator::Person(person_id) => json!({
            "kind": "person",
            "personId": person_id,
        }),
    };
    let state = match record.state {
        RegisteredSessionState::Active {} => json!({ "state": "active" }),
        RegisteredSessionState::Closed { at } => {
            json!({"state":"closed","at":at.to_rfc3339_opts(SecondsFormat::Millis,true)})
        }
        RegisteredSessionState::Detached { at } => json!({
            "state": "detached",
            "at": at.to_rfc3339_opts(SecondsFormat::Millis, true),
        }),
        RegisteredSessionState::Ended { cause, at } => json!({
            "state": "ended",
            "cause": cause,
            "at": at.to_rfc3339_opts(SecondsFormat::Millis, true),
        }),
    };
    json!({
        "sessionId": record.session_id,
        "address": record.address,
        "enrollmentId": record.enrollment_id,
        "workspaceId": record.workspace_id,
        "agentProgram": record.agent_program,
        "kind": kind,
        "creator": creator,
        "state": state,
        "registeredAt": record.registered_at.to_rfc3339_opts(SecondsFormat::Millis, true),
    })
}

pub(super) fn list_page_json(result: Result<ListSessionsPage, SessionListError>) -> Value {
    match result {
        Ok(page) => json!({
            "result": "ok",
            "sessions": page.sessions.into_iter().map(registered_session_json).collect::<Vec<_>>(),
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

#[derive(sqlx::FromRow)]
struct StoredSessionRowSnapshot {
    session_state: String,
    attachment_generation: i64,
    settled_cause: Option<String>,
    settled_at: Option<String>,
}

pub(super) async fn stored_session_row_json(
    transaction: &DoTransaction,
    session_id: &CentralSessionId,
) -> std::result::Result<Value, SessionCaseError> {
    let row = sqlx::query_as::<Do, StoredSessionRowSnapshot>(
        "SELECT session_state, attachment_generation, settled_cause, settled_at FROM actor_machine_sessions WHERE central_session_id = ?",
    )
    .bind(session_id.as_str())
    .fetch_optional(transaction)
    .await?;
    Ok(row.map_or(Value::Null, |stored| {
        json!({
            "sessionState": stored.session_state,
            "attachmentGeneration": stored.attachment_generation,
            "settledCause": stored.settled_cause,
            "settledAt": stored.settled_at,
        })
    }))
}

/// The caller's machine, enrolled, with the fixture workspace allowed, and
/// `unrelated_sessions` active sessions of its own.
pub(super) async fn seed(
    transaction: &DoTransaction,
    caller: &SessionLookupScope,
    unrelated_sessions: i64,
) -> std::result::Result<(), SessionCaseError> {
    if !(0..=10_000).contains(&unrelated_sessions) {
        return Err(SessionCaseError::InvalidFixture);
    }
    query("INSERT INTO directory_workspaces (workspace_id,name,state,created_at,updated_at) VALUES (?,'Fixture workspace','active',?,?)")
        .bind(FIXTURE_WORKSPACE).bind(FIXED_TIME).bind(FIXED_TIME)
        .execute(transaction).await?;
    enroll_machine(
        transaction,
        &caller.machine_id,
        &caller.enrollment_id,
        "019ac1c0-0000-7000-8000-000000000003",
    )
    .await?;
    query("INSERT INTO signin_authorization_floors SELECT id,3,'active','fixture',0,0,0 FROM signin_organization_identity").execute(transaction).await?;
    query("INSERT INTO signin_person_authorization_floors SELECT '019ac1c0-0000-7000-8000-000000000005',id,'019ac1c0-0000-7000-8000-000000000004',4,'active',0,0 FROM signin_organization_identity").execute(transaction).await?;
    query("INSERT INTO workspace_members (membership_id,workspace_id,person_id,role,state,membership_generation,added_via,added_by_person_id,created_at,updated_at) VALUES ('019ac1c0-0000-7000-8000-000000000006',?,'019ac1c0-0000-7000-8000-000000000004','workspace_manager','active',1,'owner_self_join','019ac1c0-0000-7000-8000-000000000004',?,?)")
        .bind(FIXTURE_WORKSPACE).bind(FIXED_TIME).bind(FIXED_TIME).execute(transaction).await?;
    if unrelated_sessions > 0 {
        insert_identities(transaction, 1, unrelated_sessions).await?;
        query("WITH RECURSIVE fixture_seq(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM fixture_seq WHERE n < ?) INSERT INTO actor_machine_sessions (central_session_id,launch_machine_id,launch_enrollment_id,launch_agent_session_id,current_machine_id,current_enrollment_id,current_agent_session_id,attachment_generation,workspace_id,agent_program,session_kind,creator_kind,secret_hash,secret_binding_state,session_state,registered_at,created_at,updated_at) SELECT printf('019bc1c0-0000-7000-8000-%012x', n),?,?,printf('unrelated-%d', n),?,?,printf('unrelated-%d', n),1,?,'codex','ordinary','operator',?,'confirmed','active',?,?,? FROM fixture_seq")
            .bind(unrelated_sessions)
            .bind(caller.machine_id.as_str()).bind(caller.enrollment_id.as_str())
            .bind(caller.machine_id.as_str()).bind(caller.enrollment_id.as_str())
            .bind(FIXTURE_WORKSPACE).bind(UNUSED_SECRET_HASH)
            .bind(FIXED_TIME).bind(FIXED_TIME).bind(FIXED_TIME)
            .execute(transaction).await?;
        query("WITH RECURSIVE fixture_seq(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM fixture_seq WHERE n < ?) INSERT INTO actor_session_address_claims (claim_id,central_session_id,machine_id,agent_session_id,created_at,updated_at) SELECT printf('019bc1c1-0000-7000-8000-%012x', n),printf('019bc1c0-0000-7000-8000-%012x', n),?,printf('unrelated-%d', n),?,? FROM fixture_seq")
            .bind(unrelated_sessions)
            .bind(caller.machine_id.as_str())
            .bind(FIXED_TIME).bind(FIXED_TIME)
            .execute(transaction).await?;
    }
    Ok(())
}

/// The idle enrollment ends and the machine enrolls again at once.
pub(super) async fn replace_idle_enrollment(
    transaction: &DoTransaction,
    caller: &SessionLookupScope,
    replacement_id: &EnrollmentId,
    ended_at: &str,
) -> std::result::Result<(), SessionCaseError> {
    query("UPDATE login_machine_approvals SET state='ended',end_reason='idle',last_grant_at=NULL,ended_at=?,updated_at=? WHERE approval_id=?")
        .bind(ended_at).bind(ended_at).bind(caller.enrollment_id.as_str())
        .execute(transaction).await?;
    query("UPDATE login_machines SET enrollment_generation=3,updated_at=? WHERE machine_id=?")
        .bind(ended_at)
        .bind(caller.machine_id.as_str())
        .execute(transaction)
        .await?;
    query("INSERT INTO login_machine_approvals (approval_id,request_id,machine_id,label,allowed_workspaces,state,approved_by_person_id,permission_checked,base_generation,code_expires_at,machine_client_id,last_grant_at,created_at,updated_at) VALUES (?,'019ac1c0-0000-7000-8000-000000000096',?,'Test machine','[]','enrolled','019ac1c0-0000-7000-8000-000000000004','machine:enroll',2,?,?,?,?,?)")
        .bind(replacement_id.as_str()).bind(caller.machine_id.as_str())
        .bind(FIXED_TIME).bind(replacement_id.as_str()).bind(FIXED_TIME)
        .bind(ended_at).bind(ended_at).execute(transaction).await?;
    Ok(())
}

pub(super) async fn add_machine(
    transaction: &DoTransaction,
    machine_id: &MachineId,
    enrollment_id: &EnrollmentId,
    request_id: &str,
) -> std::result::Result<(), SessionCaseError> {
    enroll_machine(transaction, machine_id, enrollment_id, request_id).await
}

/// An enrolled machine that may use the fixture workspace. The enrollment's
/// id doubles as the allowance's.
async fn enroll_machine(
    transaction: &DoTransaction,
    machine_id: &MachineId,
    enrollment_id: &EnrollmentId,
    request_id: &str,
) -> std::result::Result<(), SessionCaseError> {
    query("INSERT INTO login_machines (machine_id,label,state,enrollment_generation,created_at,updated_at) VALUES (?,'Test machine','enrolled',1,?,?)")
        .bind(machine_id.as_str()).bind(FIXED_TIME).bind(FIXED_TIME)
        .execute(transaction).await?;
    query("INSERT INTO login_machine_approvals (approval_id,request_id,machine_id,label,allowed_workspaces,state,approved_by_person_id,permission_checked,base_generation,code_expires_at,machine_client_id,last_grant_at,created_at,updated_at) VALUES (?,?,?,'Test machine','[]','enrolled','019ac1c0-0000-7000-8000-000000000004','machine:enroll',0,?,?,?,?,?)")
        .bind(enrollment_id.as_str()).bind(request_id).bind(machine_id.as_str())
        .bind(FIXED_TIME).bind(enrollment_id.as_str()).bind(FIXED_TIME)
        .bind(FIXED_TIME).bind(FIXED_TIME).execute(transaction).await?;
    query("INSERT INTO login_machine_allowances (allowance_id,machine_id,workspace_id,state,change_request_id,change_origin,created_at,updated_at) VALUES (?,?,?,'active','fixture','person',?,?)")
        .bind(enrollment_id.as_str()).bind(machine_id.as_str()).bind(FIXTURE_WORKSPACE)
        .bind(FIXED_TIME).bind(FIXED_TIME)
        .execute(transaction).await?;
    Ok(())
}

async fn insert_identities(
    transaction: &DoTransaction,
    first: i64,
    last: i64,
) -> std::result::Result<(), SessionCaseError> {
    query("WITH RECURSIVE fixture_seq(n) AS (SELECT ? UNION ALL SELECT n + 1 FROM fixture_seq WHERE n < ?) INSERT INTO actor_identities (actor_id,actor_kind,created_at,updated_at) SELECT printf('019bc1c0-0000-7000-8000-%012x', n),'session',?,? FROM fixture_seq")
        .bind(first).bind(last).bind(FIXED_TIME).bind(FIXED_TIME)
        .execute(transaction).await?;
    Ok(())
}

pub(super) async fn seed_old_session(
    transaction: &DoTransaction,
    caller: &SessionLookupScope,
    claim_id: &str,
    session_id: &CentralSessionId,
    agent_session_id: &SessionId,
    registered_at: &str,
) -> std::result::Result<(), SessionCaseError> {
    query("INSERT INTO actor_identities (actor_id,actor_kind,created_at,updated_at) VALUES (?,'session',?,?)")
        .bind(session_id.as_str()).bind(registered_at).bind(registered_at)
        .execute(transaction).await?;
    query("INSERT INTO actor_machine_sessions (central_session_id,launch_machine_id,launch_enrollment_id,launch_agent_session_id,current_machine_id,current_enrollment_id,current_agent_session_id,attachment_generation,workspace_id,agent_program,session_kind,creator_kind,secret_hash,secret_binding_state,session_state,registered_at,created_at,updated_at) VALUES (?,?,?,?,?,?,?,1,?,'codex','ordinary','operator',?,'confirmed','active',?,?,?)")
        .bind(session_id.as_str())
        .bind(caller.machine_id.as_str())
        .bind(caller.enrollment_id.as_str())
        .bind(agent_session_id.as_str())
        .bind(caller.machine_id.as_str())
        .bind(caller.enrollment_id.as_str())
        .bind(agent_session_id.as_str())
        .bind(FIXTURE_WORKSPACE)
        .bind(UNUSED_SECRET_HASH)
        .bind(registered_at)
        .bind(registered_at)
        .bind(registered_at)
        .execute(transaction).await?;
    query("INSERT INTO actor_session_address_claims (claim_id,central_session_id,machine_id,agent_session_id,created_at,updated_at) VALUES (?,?,?,?,?,?)")
        .bind(claim_id)
        .bind(session_id.as_str())
        .bind(caller.machine_id.as_str())
        .bind(agent_session_id.as_str())
        .bind(registered_at)
        .bind(registered_at)
        .execute(transaction).await?;
    Ok(())
}

/// 10,000 sessions: 1,000 recent on the caller's machine, 8,500 on another
/// machine (100 recent), and 500 old ended ones on the caller's machine.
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
    insert_identities(transaction, 1, 10_000).await?;
    query("WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM seq WHERE n < 1000) INSERT INTO actor_machine_sessions (central_session_id,launch_machine_id,launch_enrollment_id,launch_agent_session_id,current_machine_id,current_enrollment_id,current_agent_session_id,attachment_generation,workspace_id,agent_program,session_kind,creator_kind,secret_hash,secret_binding_state,session_state,registered_at,created_at,updated_at) SELECT printf('019bc1c0-0000-7000-8000-%012x', n),?,?,printf('ma-%d', n),?,?,printf('ma-%d', n),1,?,'codex','ordinary','operator',?,'confirmed','active',printf('2026-11-22T09:%02d:%02d.000Z', (n / 60) % 60, n % 60),?,? FROM seq")
        .bind(caller.machine_id.as_str()).bind(caller.enrollment_id.as_str())
        .bind(caller.machine_id.as_str()).bind(caller.enrollment_id.as_str())
        .bind(FIXTURE_WORKSPACE).bind(UNUSED_SECRET_HASH)
        .bind(FIXED_TIME).bind(FIXED_TIME).execute(transaction).await?;
    query("WITH RECURSIVE seq(n) AS (SELECT 1001 UNION ALL SELECT n + 1 FROM seq WHERE n < 9500) INSERT INTO actor_machine_sessions (central_session_id,launch_machine_id,launch_enrollment_id,launch_agent_session_id,current_machine_id,current_enrollment_id,current_agent_session_id,attachment_generation,workspace_id,agent_program,session_kind,creator_kind,secret_hash,secret_binding_state,session_state,registered_at,created_at,updated_at) SELECT printf('019bc1c0-0000-7000-8000-%012x', n),?,?,printf('mb-%d', n),?,?,printf('mb-%d', n),1,?,'claude','ordinary','operator',?,'confirmed','active',CASE WHEN n > 9400 THEN printf('2026-11-22T09:50:%02d.000Z', n % 60) ELSE '2026-10-10T10:00:00.000Z' END,?,? FROM seq")
        .bind(other_machine_id.as_str()).bind(other_enrollment_id.as_str())
        .bind(other_machine_id.as_str()).bind(other_enrollment_id.as_str())
        .bind(FIXTURE_WORKSPACE).bind(UNUSED_SECRET_HASH)
        .bind(FIXED_TIME).bind(FIXED_TIME).execute(transaction).await?;
    query("WITH RECURSIVE seq(n) AS (SELECT 9501 UNION ALL SELECT n + 1 FROM seq WHERE n < 10000) INSERT INTO actor_machine_sessions (central_session_id,launch_machine_id,launch_enrollment_id,launch_agent_session_id,current_machine_id,current_enrollment_id,current_agent_session_id,attachment_generation,workspace_id,agent_program,session_kind,creator_kind,secret_hash,secret_binding_state,session_state,registered_at,settled_cause,settled_at,created_at,updated_at) SELECT printf('019bc1c0-0000-7000-8000-%012x', n),?,?,printf('mc-%d', n),?,?,printf('mc-%d', n),1,?,'cursor','ordinary','operator',?,'confirmed','ended','2026-10-01T10:00:00.000Z','given_up','2026-10-01T10:00:01.000Z',?,? FROM seq")
        .bind(caller.machine_id.as_str()).bind(caller.enrollment_id.as_str())
        .bind(caller.machine_id.as_str()).bind(caller.enrollment_id.as_str())
        .bind(FIXTURE_WORKSPACE).bind(UNUSED_SECRET_HASH)
        .bind(FIXED_TIME).bind(FIXED_TIME).execute(transaction).await?;
    query("UPDATE actor_machine_sessions SET session_kind='delegate', creator_kind='session', creator_actor_id='019bc1c0-0000-7000-8000-000000000001' WHERE central_session_id IN ('019bc1c0-0000-7000-8000-0000000003e0','019bc1c0-0000-7000-8000-0000000003e1','019bc1c0-0000-7000-8000-0000000003e2','019bc1c0-0000-7000-8000-0000000003e3','019bc1c0-0000-7000-8000-0000000003e4')")
        .execute(transaction).await?;
    query("INSERT INTO actor_delegates (delegate_session_id,parent_session_id,created_at,updated_at) SELECT central_session_id,'019bc1c0-0000-7000-8000-000000000001',?,? FROM actor_machine_sessions WHERE session_kind='delegate'")
        .bind(FIXED_TIME).bind(FIXED_TIME).execute(transaction).await?;
    Ok(())
}

pub(super) async fn drop_list_indexes(
    transaction: &DoTransaction,
) -> std::result::Result<(), SessionCaseError> {
    query("DROP INDEX actor_machine_sessions_by_registered")
        .execute(transaction)
        .await?;
    query("DROP INDEX actor_machine_sessions_by_machine_registered")
        .execute(transaction)
        .await?;
    Ok(())
}
