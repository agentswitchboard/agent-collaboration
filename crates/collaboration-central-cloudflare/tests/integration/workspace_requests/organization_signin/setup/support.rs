//! Shared person-link create calls and opaque owning-row comparisons.
pub(super) use super::super::support::{Fixture, ORG, REVISIONS, person_revision};
use central_storage::SqlValue;
pub(super) use collaboration_central_conformance::{
    ConformanceResult as Result,
    signin_fixtures::{self as signed, NOW_SECONDS},
};
pub(super) use serde_json::{Value, json};

pub(super) fn number(value: i64) -> SqlValue {
    SqlValue::Integer(value.try_into().unwrap())
}
pub(super) fn text(value: impl ToString) -> SqlValue {
    SqlValue::Text(value.to_string())
}
pub(super) fn operation(serial: u16) -> String {
    format!("019f0000-0000-7000-8000-00000000d{serial:03x}")
}

/// A provisioned organization with the owner's and the member's floors.
pub(super) async fn ready() -> Fixture {
    let f = Fixture::new().await;
    assert_eq!(f.provision().await.0, 200);
    f.floors().await;
    assert_eq!(f.post(REVISIONS,&json!({"kind":"person","organizationId":ORG,"personId":signed::MEMBER,"subjectId":signed::MEMBER_SUBJECT,"revision":1,"state":"active"})).await.0,200);
    f
}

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
/// The link-level refusal a person sees when central rolls back or fails.
pub(super) fn central_fault() -> Value {
    json!({"kind":"refused","reason":{"kind":"centralFault"}})
}

pub(super) async fn durable_effects(f: &Fixture) -> Vec<Vec<Vec<SqlValue>>> {
    let mut rows = vec![];
    for sql in [
        "SELECT * FROM directory_workspaces ORDER BY workspace_id",
        "SELECT * FROM runtime_request_log ORDER BY request_id",
        "SELECT * FROM signin_change_records ORDER BY id",
        collaboration_central_conformance::canonical_actor_readback!(
            "SELECT * FROM canonical_actors ORDER BY actor_identity_id"
        ),
        "SELECT * FROM workspace_members ORDER BY membership_id",
        "SELECT * FROM workspace_member_events ORDER BY event_id",
    ] {
        rows.push(f.read(sql).await.rows);
    }
    rows
}
pub(super) async fn all_effects(f: &Fixture) -> Vec<Vec<Vec<SqlValue>>> {
    let mut rows = durable_effects(f).await;
    for sql in [
        "SELECT * FROM admin_used_requests ORDER BY id",
        "SELECT * FROM signin_authorization_floors ORDER BY id",
        "SELECT * FROM signin_person_authorization_floors ORDER BY id",
    ] {
        rows.push(f.read(sql).await.rows);
    }
    rows
}
pub(super) async fn crash(f: &Fixture) {
    let reset: std::result::Result<bool, central_storage::StoreFailure> =
        f.runtime().await.control("crash", &()).await;
    assert!(reset.is_err());
    f.runtime().await;
}
/// Run one fixture statement on the owning store, whatever rows it touches.
pub(super) async fn apply(f: &Fixture, sql: &'static str, args: Vec<SqlValue>) {
    use central_storage::{
        AlarmUpdate, BatchOutcome, GuardedStatement, RowExpectation, Statement, StatementBatch,
    };
    let outcome = f
        .runtime()
        .await
        .run_batch(StatementBatch {
            statements: vec![GuardedStatement {
                statement: Statement { sql, args },
                expect: RowExpectation::Any,
            }],
            alarm: AlarmUpdate::Unchanged,
        })
        .await;
    assert!(
        matches!(outcome, Ok(BatchOutcome::Applied { .. })),
        "fixture statement refused"
    );
}
