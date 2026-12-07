//! People, live floors and calls shared by the workspace governance tests
//! (`workspace-collaboration/DEL-04`), on the Workerd host's real Durable
//! Object store. The twin of the Tokio host's support: each call runs the
//! runtime's own governance entry point inside the object, at this fixture's
//! injected time.
use super::support::{Fixture, HeldClock, id};
use super::workerd_host::RemoteRuntime;
use central_link_protocol::person_link_rpc::{
    UpdateOrgWorkspaceSettings, UpdateOrgWorkspaceSettingsReply, WorkspaceJoinRequestOp,
    WorkspaceJoinRequestReply, WorkspaceMemberRecord, WorkspaceMembershipReply,
    WorkspaceMembershipRequest,
};
use central_storage::{SqlValue, Statement, StoreFailure};
use collaboration_central_conformance::signin_fixtures as signed;
use collaboration_central_core::OrganizationAdminResult;
use fleet_identity_protocol::OrganizationId;
use fleet_signin::FleetPermission;
use runtime_primitives::Clock;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::sync::{Arc, atomic::Ordering};
use workspace_ids::{PersonId, RequestId, WorkspaceId};

/// Fixture people, by number; each has a Sign-in floor unless noted.
pub(super) const OWNER: u32 = 0xa01;
pub(super) const ORG_MANAGER: u32 = 0xa02;
pub(super) const ALICE: u32 = 0xa03;
pub(super) const BOB: u32 = 0xa04;
pub(super) const SECOND_OWNER: u32 = 0xa05;
/// A person Sign-in has never told this organization about.
pub(super) const STRANGER: u32 = 0xa06;

/// The organization's object and the fixture's one injected clock.
pub(super) struct Runtime {
    remote: Arc<RemoteRuntime>,
    clock: Arc<HeldClock>,
    organization: OrganizationId,
}

/// The three organization roles and the permissions Sign-in would grant.
#[derive(Clone, Copy)]
pub(super) enum OrgRole {
    Owner,
    Manager,
    Member,
}

fn permissions(role: OrgRole) -> Vec<FleetPermission> {
    use FleetPermission as P;
    match role {
        OrgRole::Owner => vec![
            P::ViewOrganization,
            P::CreateWorkspace,
            P::DecideApproval,
            P::JoinAnyWorkspace,
            P::DiscoverWorkspaces,
            P::ManageOrgWorkspaceSettings,
        ],
        OrgRole::Manager => vec![
            P::ViewOrganization,
            P::CreateWorkspace,
            P::DecideApproval,
            P::DiscoverWorkspaces,
            P::ManageOrgWorkspaceSettings,
        ],
        OrgRole::Member => vec![P::ViewOrganization, P::DecideApproval],
    }
}

/// A person acting with an organization role, as the object builds the
/// governance caller against the floors it stores at each call.
#[derive(Clone)]
pub(super) struct GovernanceCaller {
    person: PersonId,
    permissions: Vec<FleetPermission>,
    second_factor_fresh: bool,
}

impl GovernanceCaller {
    fn wire(&self) -> Value {
        json!({
            "person": self.person,
            "permissions": self.permissions,
            "secondFactorFresh": self.second_factor_fresh,
        })
    }
}

pub(super) fn person(number: u32) -> PersonId {
    id(number)
}

pub(super) fn op(number: u32) -> RequestId {
    id(number)
}

/// The fixture's organization object with its organization floor and every
/// fixture person's floor (except the stranger) stored.
pub(super) async fn governance(fixture: &Fixture) -> Runtime {
    let organization = fixture.caller.organization_id.clone();
    let runtime = Runtime {
        remote: fixture.host.central(&organization).await,
        clock: fixture.clock.clone(),
        organization,
    };
    deliver_floor(
        &runtime,
        json!({
            "kind": "organization",
            "organizationId": runtime.organization.as_str(),
            "revision": 3,
            "state": "active",
            "permissionPolicyDigest": signed::POLICY,
        }),
    )
    .await;
    for number in [OWNER, ORG_MANAGER, ALICE, BOB, SECOND_OWNER] {
        set_person_floor(&runtime, number, 1, "active").await;
    }
    runtime
}

/// Store a person floor revision, as Sign-in pushes one.
pub(super) async fn set_person_floor(runtime: &Runtime, number: u32, revision: i64, state: &str) {
    deliver_floor(
        runtime,
        json!({
            "kind": "person",
            "organizationId": runtime.organization.as_str(),
            "personId": person(number).as_str(),
            "subjectId": id::<WorkspaceId>(number + 0x1000).as_str(),
            "revision": revision,
            "state": state,
        }),
    )
    .await;
}

async fn deliver_floor(runtime: &Runtime, revision: Value) {
    let answer = governance_answer(runtime, json!({"kind": "floor", "revision": revision})).await;
    assert_eq!(answer["kind"], "answered", "floor refused: {answer}");
}

/// `number` as a caller with `role`'s permissions; `fresh` is a second
/// factor within 900 seconds.
pub(super) async fn caller(
    _runtime: &Runtime,
    number: u32,
    role: OrgRole,
    fresh: bool,
) -> GovernanceCaller {
    GovernanceCaller {
        person: person(number),
        permissions: permissions(role),
        second_factor_fresh: fresh,
    }
}

/// A fresh workspace created by `caller`, who becomes its first manager.
pub(super) async fn create(
    runtime: &Runtime,
    caller: &GovernanceCaller,
    operation: u32,
    name: &str,
) -> WorkspaceId {
    let call = json!({"kind": "createWorkspace", "caller": caller.wire(),
        "operationId": op(operation), "name": name});
    match governance_call::<OrganizationAdminResult>(runtime, call)
        .await
        .unwrap()
    {
        OrganizationAdminResult::Applied { workspace } => {
            workspace.workspace_id.as_str().parse().unwrap()
        }
        other @ OrganizationAdminResult::Refused { .. } => {
            panic!("workspace create refused: {other:?}")
        }
    }
}

/// One membership call; a store failure is returned as the runtime gave it.
pub(super) async fn execute_membership(
    runtime: &Runtime,
    caller: &GovernanceCaller,
    request: WorkspaceMembershipRequest,
) -> Result<WorkspaceMembershipReply, StoreFailure> {
    let call = json!({"kind": "membership", "caller": caller.wire(), "request": request});
    governance_call(runtime, call).await
}

pub(super) async fn membership(
    runtime: &Runtime,
    caller: &GovernanceCaller,
    request: WorkspaceMembershipRequest,
) -> WorkspaceMembershipReply {
    execute_membership(runtime, caller, request).await.unwrap()
}

/// One Ask-to-Join call; a store failure is returned as the runtime gave it.
pub(super) async fn execute_join(
    runtime: &Runtime,
    caller: &GovernanceCaller,
    op: WorkspaceJoinRequestOp,
) -> Result<WorkspaceJoinRequestReply, StoreFailure> {
    let call = json!({"kind": "joinRequest", "caller": caller.wire(), "op": op});
    governance_call(runtime, call).await
}

pub(super) async fn join(
    runtime: &Runtime,
    caller: &GovernanceCaller,
    op: WorkspaceJoinRequestOp,
) -> WorkspaceJoinRequestReply {
    execute_join(runtime, caller, op).await.unwrap()
}

pub(super) async fn org_settings(
    runtime: &Runtime,
    caller: &GovernanceCaller,
    request: UpdateOrgWorkspaceSettings,
) -> UpdateOrgWorkspaceSettingsReply {
    let call = json!({"kind": "orgSettings", "caller": caller.wire(), "request": request});
    governance_call(runtime, call).await.unwrap()
}

/// The full membership roster of `workspace`, as an active manager lists it.
pub(super) async fn roster(
    runtime: &Runtime,
    manager: &GovernanceCaller,
    workspace: &WorkspaceId,
) -> Vec<WorkspaceMemberRecord> {
    match membership(
        runtime,
        manager,
        WorkspaceMembershipRequest::ListMembers {
            workspace_id: workspace.clone(),
            after: None,
            limit: 100.try_into().unwrap(),
        },
    )
    .await
    {
        WorkspaceMembershipReply::MembersPage {
            members,
            next: None,
        } => members,
        other => panic!("roster refused: {other:?}"),
    }
}

/// Owning-store readback of one query.
pub(super) async fn rows(
    runtime: &Runtime,
    sql: &'static str,
    args: Vec<SqlValue>,
) -> Vec<Vec<SqlValue>> {
    runtime
        .remote
        .read(Statement { sql, args })
        .await
        .unwrap()
        .rows
}

/// A fixture write to the owning store that must touch exactly one row.
pub(super) async fn apply_exact(runtime: &Runtime, sql: &'static str, args: Vec<SqlValue>) {
    let outcome = runtime
        .remote
        .run_batch(central_storage::StatementBatch {
            statements: vec![central_storage::GuardedStatement {
                statement: Statement { sql, args },
                expect: central_storage::RowExpectation::Exactly(1),
            }],
            alarm: central_storage::AlarmUpdate::Unchanged,
        })
        .await
        .unwrap();
    assert!(
        matches!(outcome, central_storage::BatchOutcome::Applied { .. }),
        "{outcome:?}"
    );
}

pub(super) fn integer(value: i64) -> SqlValue {
    SqlValue::Integer(value.try_into().unwrap())
}

/// Moves the fixture's one clock; the object takes it at its next call.
pub(super) fn advance(runtime: &Runtime, step: std::time::Duration) {
    let step = i64::try_from(step.as_millis()).unwrap();
    runtime.clock.0.fetch_add(step, Ordering::SeqCst);
}

/// The object applies `operation`'s next write and then loses its answer.
pub(super) async fn lose_reply_after_apply(runtime: &Runtime, operation: RequestId) {
    let _: bool = runtime
        .remote
        .control("lose-reply", &operation)
        .await
        .unwrap();
}

async fn governance_call<T: DeserializeOwned>(
    runtime: &Runtime,
    call: Value,
) -> Result<T, StoreFailure> {
    let answer = governance_answer(runtime, call).await;
    match answer["kind"].as_str() {
        Some("answered") => Ok(serde_json::from_value(answer["reply"].clone()).unwrap()),
        Some("failed") => Err(serde_json::from_value(answer["failure"].clone()).unwrap()),
        _ => panic!("governance fixture refused the call: {answer}"),
    }
}

async fn governance_answer(runtime: &Runtime, call: Value) -> Value {
    let now = runtime.clock.now().unix_millis();
    let _: bool = runtime.remote.control("clock", &now).await.unwrap();
    runtime
        .remote
        .control("raw-workspace-governance", &(&runtime.organization, call))
        .await
        .unwrap()
}
