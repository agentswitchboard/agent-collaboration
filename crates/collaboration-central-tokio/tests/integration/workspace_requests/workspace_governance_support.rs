//! People, live floors and calls shared by the workspace governance tests
//! (`workspace-collaboration/DEL-04`), on the Tokio host's real store.
use super::support::{Fixture, id, organization, signed};
use central_link_protocol::person_link_rpc::{
    UpdateOrgWorkspaceSettings, UpdateOrgWorkspaceSettingsReply, WorkspaceJoinRequestOp,
    WorkspaceJoinRequestReply, WorkspaceMemberRecord, WorkspaceMembershipReply,
    WorkspaceMembershipRequest,
};
use central_storage::{SqlValue, Statement};
use collaboration_central_core::{GovernanceCaller, OrganizationAdminResult, WorkspaceRuntime};
use collaboration_central_tokio::{ObjectStorage, TokioWorkspaceStores};
use fleet_signin::FleetPermission;
use std::sync::Arc;
use workspace_ids::{PersonId, RequestId, WorkspaceId};

pub(super) type Runtime = Arc<WorkspaceRuntime<ObjectStorage, TokioWorkspaceStores>>;

/// Fixture people, by number; each has a Sign-in floor unless noted.
pub(super) const OWNER: u32 = 0xa01;
pub(super) const ORG_MANAGER: u32 = 0xa02;
pub(super) const ALICE: u32 = 0xa03;
pub(super) const BOB: u32 = 0xa04;
pub(super) const SECOND_OWNER: u32 = 0xa05;
/// A person Sign-in has never told this organization about.
pub(super) const STRANGER: u32 = 0xa06;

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

pub(super) fn person(number: u32) -> PersonId {
    id(number)
}

pub(super) fn op(number: u32) -> RequestId {
    id(number)
}

/// The fixture's organization runtime with its organization floor and every
/// fixture person's floor (except the stranger) stored.
pub(super) async fn governance(fixture: &Fixture) -> Runtime {
    let runtime = fixture.host.central(&organization()).await.unwrap();
    let floor = serde_json::json!({
        "kind": "organization",
        "organizationId": organization().as_str(),
        "revision": 3,
        "state": "active",
        "permissionPolicyDigest": signed::POLICY,
    });
    runtime
        .deliver_authorization_revision(&serde_json::from_value(floor).unwrap())
        .await
        .unwrap();
    for number in [OWNER, ORG_MANAGER, ALICE, BOB, SECOND_OWNER] {
        set_person_floor(&runtime, number, 1, "active").await;
    }
    runtime
}

/// Store a person floor revision, as Sign-in pushes one.
pub(super) async fn set_person_floor(runtime: &Runtime, number: u32, revision: i64, state: &str) {
    let floor = serde_json::json!({
        "kind": "person",
        "organizationId": organization().as_str(),
        "personId": person(number).as_str(),
        "subjectId": id::<WorkspaceId>(number + 0x1000).as_str(),
        "revision": revision,
        "state": state,
    });
    runtime
        .deliver_authorization_revision(&serde_json::from_value(floor).unwrap())
        .await
        .unwrap();
}

/// `number` as a caller with `role`'s permissions; `fresh` is a second
/// factor within 900 seconds.
pub(super) async fn caller(
    runtime: &Runtime,
    number: u32,
    role: OrgRole,
    fresh: bool,
) -> GovernanceCaller {
    runtime
        .governance_caller(&person(number), permissions(role), fresh)
        .await
        .unwrap()
}

/// A fresh workspace created by `caller`, who becomes its first manager.
pub(super) async fn create(
    runtime: &Runtime,
    caller: &GovernanceCaller,
    operation: u32,
    name: &str,
) -> WorkspaceId {
    match runtime
        .create_workspace_as(caller, &op(operation), name)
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

pub(super) async fn membership(
    runtime: &Runtime,
    caller: &GovernanceCaller,
    request: WorkspaceMembershipRequest,
) -> WorkspaceMembershipReply {
    runtime
        .execute_workspace_membership(caller, request)
        .await
        .unwrap()
}

/// One Ask-to-Join call; a store failure is returned as the runtime gave it.
pub(super) async fn execute_join(
    runtime: &Runtime,
    caller: &GovernanceCaller,
    op: WorkspaceJoinRequestOp,
) -> Result<WorkspaceJoinRequestReply, central_storage::StoreFailure> {
    runtime.execute_workspace_join_request(caller, op).await
}

pub(super) async fn join(
    runtime: &Runtime,
    caller: &GovernanceCaller,
    op: WorkspaceJoinRequestOp,
) -> WorkspaceJoinRequestReply {
    execute_join(runtime, caller, op).await.unwrap()
}

/// A fixture write to the owning store that must touch exactly one row.
pub(super) async fn apply_exact(runtime: &Runtime, sql: &'static str, args: Vec<SqlValue>) {
    let outcome = runtime
        .runtime()
        .statement_host()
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

pub(super) async fn org_settings(
    runtime: &Runtime,
    caller: &GovernanceCaller,
    request: UpdateOrgWorkspaceSettings,
) -> UpdateOrgWorkspaceSettingsReply {
    runtime
        .execute_org_workspace_settings(caller, request)
        .await
        .unwrap()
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
        .runtime()
        .statement_host()
        .read(Statement { sql, args })
        .await
        .unwrap()
        .rows
}

pub(super) fn integer(value: i64) -> SqlValue {
    SqlValue::Integer(value.try_into().unwrap())
}
