//! Shared person-link create calls and opaque owning-row comparisons.
pub(super) use super::super::support::*;
use central_storage::SqlValue;
use serde_json::{Value, json};

/// One person-link create; returns its answered body.
pub(super) async fn create(
    f: &Fixture,
    person: &signed::Person,
    operation: &str,
    name: &str,
    description: &str,
) -> Result<Value> {
    f.person_answer(
        person,
        "createOrganizationWorkspace",
        json!({"operationId":operation,"name":name,"description":description}),
    )
    .await
}
/// The created answer for `operation`.
pub(super) fn created(operation: &str, name: &str, description: &str) -> Value {
    json!({"result":"created","workspace":{
        "workspaceId":operation,"name":name,"description":description,"state":"active"
    }})
}
/// A create refusal of `kind`.
pub(super) fn refused(kind: &str) -> Value {
    json!({"result":"refused","reason":{"kind":kind}})
}

pub(super) async fn durable_effects(f: &Fixture) -> Result<Vec<Vec<Vec<SqlValue>>>> {
    let mut rows = vec![];
    for sql in [
        "SELECT * FROM directory_workspaces ORDER BY workspace_id",
        "SELECT * FROM runtime_request_log ORDER BY request_id",
        "SELECT * FROM signin_change_records ORDER BY id",
        "SELECT * FROM actor_identities ORDER BY actor_id",
        "SELECT * FROM actor_persons ORDER BY actor_id",
        "SELECT * FROM workspace_members ORDER BY membership_id",
        "SELECT * FROM workspace_member_events ORDER BY event_id",
    ] {
        rows.push(f.rows(A, sql, vec![]).await?);
    }
    Ok(rows)
}
pub(super) async fn all_effects(f: &Fixture) -> Result<Vec<Vec<Vec<SqlValue>>>> {
    let mut rows = durable_effects(f).await?;
    rows.push(
        f.rows(A, "SELECT * FROM admin_used_requests ORDER BY id", vec![])
            .await?,
    );
    for sql in [
        "SELECT * FROM signin_authorization_floors ORDER BY id",
        "SELECT * FROM signin_person_authorization_floors ORDER BY id",
    ] {
        rows.push(f.rows(A, sql, vec![]).await?);
    }
    Ok(rows)
}
pub(super) async fn machine_rows(f: &Fixture) -> Result<Vec<Vec<Vec<SqlValue>>>> {
    let mut rows = vec![];
    for sql in [
        "SELECT * FROM login_machines ORDER BY machine_id",
        "SELECT name FROM sqlite_schema WHERE type='table' AND name='machine_credentials'",
        "SELECT * FROM login_machine_approvals ORDER BY approval_id",
    ] {
        rows.push(f.rows(A, sql, vec![]).await?);
    }
    Ok(rows)
}
pub(super) async fn caller(f: &Fixture) -> Result<collaboration_central_core::WorkspaceCaller> {
    f.machine_caller("setup-machine-session").await
}
