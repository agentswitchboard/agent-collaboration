//! Every refusal of a person's allowance change, over the real person socket,
//! with the stored pairs and the person's audit records read back to prove
//! the refused call changed nothing.

use super::super::{NOW_SECONDS, fresh_request_id};
use super::edge_host::PersonLinkEdgeHost;
use super::machine_management::MachineManagementCase;
use super::machine_management_fixture::{
    ALLOW, FIRST_MACHINE, PERSON_ALLOWANCE_RECORDS, SET_CALL, STORED_PAIRS, WITHDRAW, applied,
    change, enroll, expect_rows, manager, open, refused, set_call,
};
use super::machine_revocation::revoke;
use super::organization_reads::expect_call;
use crate::ConformanceResult as Result;
use central_link_protocol::person_link_rpc::RevokeOrganizationMachineEnrollmentResult;
use reqwest_websocket::WebSocket;
use serde_json::json;

const UNKNOWN_MACHINE: &str = "019f0000-0000-7000-8000-00000000fa0f";
const UNKNOWN_WORKSPACE: &str = "019f0000-0000-7000-8000-00000000fa1f";

/// A machine with no allowance is refused `state: "active"`; nothing is stored.
pub(super) async fn check_allow_refusal(
    host: &impl PersonLinkEdgeHost,
    socket: &mut WebSocket,
    workspace: &str,
    case: MachineManagementCase,
) -> Result<()> {
    let organization = host.organization();
    let enrollment = enroll(host, FIRST_MACHINE, &[]).await?.enrollment;
    let mut actor = manager(organization)?;
    let (machine, target, reason) = match case {
        MachineManagementCase::RefusedWithoutPermission => {
            actor.permissions.retain(|permission| permission != ALLOW);
            (FIRST_MACHINE, workspace, json!({"kind":"notPermitted"}))
        }
        MachineManagementCase::RefusedWithoutSecondFactor => {
            actor.second_factor_at = None;
            (
                FIRST_MACHINE,
                workspace,
                json!({"kind":"secondFactorRequired","withinSeconds":3600}),
            )
        }
        MachineManagementCase::RefusedForRevokedMachine => {
            let revoked = revoke(
                socket,
                organization,
                &fresh_request_id(NOW_SECONDS)?,
                &enrollment,
                2,
            )
            .await?;
            if revoked != (RevokeOrganizationMachineEnrollmentResult::Revoked {}) {
                return Err(format!("the machine was not revoked: {revoked:?}").into());
            }
            (FIRST_MACHINE, workspace, json!({"kind":"machineRevoked"}))
        }
        MachineManagementCase::RefusedForUnknownMachine => (
            UNKNOWN_MACHINE,
            workspace,
            json!({"kind":"machineNotFound"}),
        ),
        // Allowing needs the workspace's management (D8), checked before the
        // workspace is looked up: an unknown workspace answers like a hidden one.
        MachineManagementCase::RefusedForUnknownWorkspace => (
            FIRST_MACHINE,
            UNKNOWN_WORKSPACE,
            json!({"kind":"notPermitted"}),
        ),
        MachineManagementCase::ListsPagesAndFilters
        | MachineManagementCase::ListRefusedWithoutView
        | MachineManagementCase::AllowWithdrawReallow
        | MachineManagementCase::UnchangedOperationReplaysAfterAnotherChange
        | MachineManagementCase::ReplayAfterRenameShowsTheLiveName
        | MachineManagementCase::RefusedAtTheAllowanceLimit
        | MachineManagementCase::RefusedForInactiveWorkspace
        | MachineManagementCase::WithdrawRefusedWithoutPermission
        | MachineManagementCase::UnreadableReplyFaultsBeforeCommit => {
            return Err(format!("{case:?} is not an allow refusal case").into());
        }
    };
    let mut caller = open(host, &actor).await?;
    set_call(
        &mut caller,
        1,
        organization,
        json!({"operationId":fresh_request_id(NOW_SECONDS)?,"machineId":machine,
            "workspaceId":target,"state":"active"}),
        json!({"result":"refused","reason":reason}),
    )
    .await?;
    expect_rows(host, PERSON_ALLOWANCE_RECORDS, vec![], "a refused change").await?;
    expect_rows(host, STORED_PAIRS, vec![], "a refused change").await
}

/// A workspace being archived, then archived, refuses an allowance and keeps
/// the machine's existing pair; withdrawing from it is still applied.
pub(super) async fn check_inactive_workspace_refusal(
    host: &impl PersonLinkEdgeHost,
    socket: &mut WebSocket,
    workspace: &str,
) -> Result<()> {
    let organization = host.organization();
    enroll(host, FIRST_MACHINE, &[workspace]).await?;
    let held = vec![json!([FIRST_MACHINE, workspace, "active"])];
    for (serial, state) in [(2, "archiving"), (3, "archived")] {
        host.execute(
            "UPDATE directory_workspaces SET state=?2 WHERE workspace_id=?1",
            &[workspace, state],
        )
        .await?;
        set_call(
            socket,
            serial,
            organization,
            json!({"operationId":fresh_request_id(NOW_SECONDS)?,"machineId":FIRST_MACHINE,
                "workspaceId":workspace,"state":"active"}),
            refused("workspaceNotActive"),
        )
        .await?;
        expect_rows(host, PERSON_ALLOWANCE_RECORDS, vec![], state).await?;
        expect_rows(host, STORED_PAIRS, held.clone(), state).await?;
    }
    let withdraw = fresh_request_id(NOW_SECONDS)?;
    set_call(
        socket,
        4,
        organization,
        json!({"operationId":withdraw,"machineId":FIRST_MACHINE,
            "workspaceId":workspace,"state":"withdrawn"}),
        applied(workspace, "withdrawn"),
    )
    .await?;
    expect_rows(
        host,
        PERSON_ALLOWANCE_RECORDS,
        vec![change(&withdraw, workspace, "withdrawn", WITHDRAW)],
        "a withdrawal from an archived workspace",
    )
    .await?;
    expect_rows(
        host,
        STORED_PAIRS,
        vec![json!([FIRST_MACHINE, workspace, "withdrawn"])],
        "a withdrawal from an archived workspace",
    )
    .await
}

/// The reply's workspace name is read before the change commits: a directory
/// row that cannot be read answers `centralFault` and nothing is stored, so
/// the fault's promise that nothing changed holds.
pub(super) async fn check_unreadable_reply_faults_before_commit(
    host: &impl PersonLinkEdgeHost,
    socket: &mut WebSocket,
    workspace: &str,
) -> Result<()> {
    let organization = host.organization();
    enroll(host, FIRST_MACHINE, &[]).await?;
    host.execute(
        "UPDATE directory_workspaces SET name='' WHERE workspace_id=?1",
        &[workspace],
    )
    .await?;
    expect_call(
        socket,
        2,
        organization,
        SET_CALL,
        json!({"operationId":fresh_request_id(NOW_SECONDS)?,"machineId":FIRST_MACHINE,
            "workspaceId":workspace,"state":"active"}),
        json!({"kind":"refused","reason":{"kind":"centralFault"}}),
    )
    .await?;
    expect_rows(host, PERSON_ALLOWANCE_RECORDS, vec![], "a faulted change").await?;
    expect_rows(host, STORED_PAIRS, vec![], "a faulted change").await
}

/// Withdrawing needs `workspaceAdmin:withdrawMachine` itself: a person who may
/// only allow machines is refused, and the active pair stays as it was.
pub(super) async fn check_withdraw_refused_without_permission(
    host: &impl PersonLinkEdgeHost,
    workspace: &str,
) -> Result<()> {
    let organization = host.organization();
    enroll(host, FIRST_MACHINE, &[workspace]).await?;
    let mut actor = manager(organization)?;
    actor
        .permissions
        .retain(|permission| permission != WITHDRAW);
    if !actor
        .permissions
        .iter()
        .any(|permission| permission == ALLOW)
    {
        return Err("the caller must still hold the allow permission".into());
    }
    let mut caller = open(host, &actor).await?;
    set_call(
        &mut caller,
        1,
        organization,
        json!({"operationId":fresh_request_id(NOW_SECONDS)?,"machineId":FIRST_MACHINE,
            "workspaceId":workspace,"state":"withdrawn"}),
        refused("notPermitted"),
    )
    .await?;
    expect_rows(
        host,
        PERSON_ALLOWANCE_RECORDS,
        vec![],
        "a withdrawal without permission",
    )
    .await?;
    expect_rows(
        host,
        STORED_PAIRS,
        vec![json!([FIRST_MACHINE, workspace, "active"])],
        "a withdrawal without permission",
    )
    .await
}
