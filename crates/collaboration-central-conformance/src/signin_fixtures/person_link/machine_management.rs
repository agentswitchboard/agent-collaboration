//! A person lists the organization's machines and sets one machine's
//! allowance for one workspace over the real person socket.
//!
//! Every case runs on both hosts through [`PersonLinkEdgeHost`]: machines enroll
//! through the private sign-in entry, and each answer is compared with the
//! exact wire JSON the Switchboard UI decodes.

use super::super::{NOW_SECONDS, fresh_request_id};
use super::create_workspace::{create, expect_created};
use super::edge_host::{PersonLinkEdgeHost, install_owner_floors};
use super::machine_allowance_bounds::{check_allowance_limit, check_renamed_workspace_replay};
use super::machine_allowance_refusals::{
    check_allow_refusal, check_inactive_workspace_refusal,
    check_unreadable_reply_faults_before_commit, check_withdraw_refused_without_permission,
};
use super::machine_link_admission::{
    MachineLink,
    WorkspaceAdmission::{Admitted, NotAllowed},
};
use super::machine_management_fixture::{
    ALLOW, FIRST_MACHINE, LIST_CALL, PERSON_ALLOWANCE_RECORDS, SECOND_MACHINE, STORED_PAIRS,
    WITHDRAW, WORKSPACE_NAME, allowance, allowance_with_name, applied, audited,
    audited_person_allowances, change, enroll, expect_list, expect_rows, machine_view, manager,
    open, receipt, refused, set_call,
};
use super::machine_revocation::revoke;
use super::organization_reads::{answered, expect_call};
use crate::ConformanceResult as Result;
use central_link_protocol::person_link_rpc::RevokeOrganizationMachineEnrollmentResult;
use reqwest_websocket::WebSocket;
use serde_json::{Value, json};

const OTHER_WORKSPACE_NAME: &str = "Machine management second workspace";
const MACHINE_ADMISSION_HOME: &str = "Machine admission home";
const THIRD_MACHINE: &str = "019f0000-0000-7000-8000-00000000fa03";

#[derive(Clone, Copy, Debug)]
pub enum MachineManagementCase {
    /// Pages of two over three machines, then each state filter and the
    /// request's defaults.
    ListsPagesAndFilters,
    /// A person without `organization:view` cannot list machines.
    ListRefusedWithoutView,
    /// Allow, replay, reuses of the operation id that conflict, withdraw and
    /// allow again, with the machine's own link admitted or refused after each.
    AllowWithdrawReallow,
    /// An operation that found its pair already in the requested state still
    /// spends its id through a receipt the audit feed never shows: after
    /// another operation changes the pair, a repeat answers the first result
    /// and leaves the newer change in place.
    UnchangedOperationReplaysAfterAnotherChange,
    /// A repeat after the workspace is renamed answers the same receipt
    /// fields with the workspace's current name, and writes nothing.
    ReplayAfterRenameShowsTheLiveName,
    /// A machine using the most workspaces allowed is refused one more; it
    /// may still be confirmed in one it uses or withdrawn from one.
    RefusedAtTheAllowanceLimit,
    RefusedWithoutPermission,
    RefusedWithoutSecondFactor,
    RefusedForRevokedMachine,
    RefusedForUnknownMachine,
    RefusedForUnknownWorkspace,
    /// A workspace being archived or archived refuses an allowance; a
    /// withdrawal from it is still applied.
    RefusedForInactiveWorkspace,
    /// A person who may allow but not withdraw machines cannot withdraw one.
    WithdrawRefusedWithoutPermission,
    /// A reply that cannot be built faults before the change commits.
    UnreadableReplyFaultsBeforeCommit,
}

pub async fn check_machine_management(
    host: &impl PersonLinkEdgeHost,
    case: MachineManagementCase,
) -> Result<()> {
    host.stamp_organization().await?;
    install_owner_floors(host).await?;
    let organization = host.organization();
    let mut socket = open(host, &manager(organization)?).await?;
    let workspace = fresh_request_id(NOW_SECONDS)?;
    expect_created(
        &create(&mut socket, organization, &workspace, WORKSPACE_NAME, 1).await?,
        &workspace,
        WORKSPACE_NAME,
    )?;
    match case {
        MachineManagementCase::ListsPagesAndFilters => {
            check_list_pages(host, &mut socket, &workspace).await
        }
        MachineManagementCase::ListRefusedWithoutView => {
            enroll(host, FIRST_MACHINE, &[]).await?;
            let mut viewer = manager(organization)?;
            viewer
                .permissions
                .retain(|permission| permission != "organization:view");
            let mut refused = open(host, &viewer).await?;
            expect_call(
                &mut refused,
                1,
                organization,
                LIST_CALL,
                json!({"operationId":fresh_request_id(NOW_SECONDS)?}),
                json!({"kind":"refused","reason":{"kind":"wrongTarget"}}),
            )
            .await
        }
        MachineManagementCase::AllowWithdrawReallow => {
            check_allow_withdraw_reallow(host, &mut socket, &workspace).await
        }
        MachineManagementCase::UnchangedOperationReplaysAfterAnotherChange => {
            check_unchanged_operation_replay(host, &mut socket, &workspace).await
        }
        MachineManagementCase::ReplayAfterRenameShowsTheLiveName => {
            check_renamed_workspace_replay(host, &mut socket, &workspace).await
        }
        MachineManagementCase::RefusedAtTheAllowanceLimit => {
            check_allowance_limit(host, &mut socket, &workspace).await
        }
        MachineManagementCase::RefusedWithoutPermission
        | MachineManagementCase::RefusedWithoutSecondFactor
        | MachineManagementCase::RefusedForRevokedMachine
        | MachineManagementCase::RefusedForUnknownMachine
        | MachineManagementCase::RefusedForUnknownWorkspace => {
            check_allow_refusal(host, &mut socket, &workspace, case).await
        }
        MachineManagementCase::RefusedForInactiveWorkspace => {
            check_inactive_workspace_refusal(host, &mut socket, &workspace).await
        }
        MachineManagementCase::WithdrawRefusedWithoutPermission => {
            check_withdraw_refused_without_permission(host, &workspace).await
        }
        MachineManagementCase::UnreadableReplyFaultsBeforeCommit => {
            check_unreadable_reply_faults_before_commit(host, &mut socket, &workspace).await
        }
    }
}

/// For a pair that is absent, active, then withdrawn, operation A asks for
/// the state the pair already holds and operation B moves it away. Repeating
/// A answers A's first result, writes nothing and leaves B's pair in place;
/// reusing A's id for the other state is a conflict.
async fn check_unchanged_operation_replay(
    host: &impl PersonLinkEdgeHost,
    socket: &mut WebSocket,
    workspace: &str,
) -> Result<()> {
    let organization = host.organization();
    enroll(host, FIRST_MACHINE, &[]).await?;
    let set = async |socket: &mut WebSocket,
                     serial: u16,
                     operation: &str,
                     (state, _): (&str, &str),
                     expected: Value| {
        set_call(
            socket,
            serial,
            organization,
            json!({"operationId":operation,"machineId":FIRST_MACHINE,
                "workspaceId":workspace,"state":state}),
            expected,
        )
        .await
    };
    let (allow, withdraw) = (("active", ALLOW), ("withdrawn", WITHDRAW));
    // The pair is absent, then active, then withdrawn when A runs; A asks for
    // what it holds and B moves it away.
    let rounds = [
        (None, withdraw, allow),
        (Some(allow), allow, withdraw),
        (Some(withdraw), withdraw, allow),
    ];
    let mut recorded = Vec::new();
    let mut audited_moves = Vec::new();
    for (round, (held, unchanged, moved)) in (0_u16..).zip(rounds) {
        let held_rows: Vec<Value> = held
            .map(|(state, _)| json!([FIRST_MACHINE, workspace, state]))
            .into_iter()
            .collect();
        expect_rows(host, STORED_PAIRS, held_rows.clone(), "before A").await?;
        let serial = 2 + round * 10;
        let [first, second] = [
            fresh_request_id(NOW_SECONDS)?,
            fresh_request_id(NOW_SECONDS)?,
        ];
        set(
            socket,
            serial,
            &first,
            unchanged,
            applied(workspace, unchanged.0),
        )
        .await?;
        recorded.push(receipt(&first, workspace, unchanged.0, unchanged.1));
        expect_rows(host, STORED_PAIRS, held_rows, "A leaves the pair as it was").await?;
        set(
            socket,
            serial + 1,
            &second,
            moved,
            applied(workspace, moved.0),
        )
        .await?;
        recorded.push(change(&second, workspace, moved.0, moved.1));
        audited_moves.push((workspace, moved.0, moved.1));
        let after_second = vec![json!([FIRST_MACHINE, workspace, moved.0])];
        expect_rows(host, STORED_PAIRS, after_second.clone(), "after B").await?;
        // A again, then A's id reused for B's state.
        set(
            socket,
            serial + 2,
            &first,
            unchanged,
            applied(workspace, unchanged.0),
        )
        .await?;
        set(socket, serial + 3, &first, moved, refused("conflict")).await?;
        expect_rows(host, STORED_PAIRS, after_second, "after A is repeated").await?;
        expect_rows(
            host,
            PERSON_ALLOWANCE_RECORDS,
            recorded.clone(),
            "one record per operation, receipts for unchanged pairs",
        )
        .await?;
    }
    // The audit feed shows B's three transitions and none of A's receipts.
    let shown = audited_person_allowances(socket, 40, organization).await?;
    if shown != audited(&audited_moves) {
        return Err(format!("the audit feed shows {shown:?}, expected B's changes only").into());
    }
    Ok(())
}

async fn check_list_pages(
    host: &impl PersonLinkEdgeHost,
    socket: &mut WebSocket,
    workspace: &str,
) -> Result<()> {
    let organization = host.organization();
    let first = enroll(host, FIRST_MACHINE, &[workspace]).await?.enrollment;
    let second = enroll(host, SECOND_MACHINE, &[]).await?.enrollment;
    let third = enroll(host, THIRD_MACHINE, &[]).await?.enrollment;
    let revoked = revoke(
        socket,
        organization,
        &fresh_request_id(NOW_SECONDS)?,
        &third,
        2,
    )
    .await?;
    if revoked != (RevokeOrganizationMachineEnrollmentResult::Revoked {}) {
        return Err(format!("the third machine was not revoked: {revoked:?}").into());
    }
    let first_view = machine_view(
        FIRST_MACHINE,
        &first,
        1,
        "active",
        vec![allowance(workspace, "active")],
    );
    let second_view = machine_view(SECOND_MACHINE, &second, 1, "active", vec![]);
    // A revocation bumps the generation and withdraws every allowance; the
    // enrollment that last enrolled stays named.
    let third_view = machine_view(THIRD_MACHINE, &third, 2, "revoked", vec![]);
    let operation = fresh_request_id(NOW_SECONDS)?;
    for (serial, request, page) in [
        (
            3,
            json!({"operationId":operation,"after":null,"limit":2,"stateFilter":"all"}),
            json!({"machines":[first_view, second_view],"next":SECOND_MACHINE}),
        ),
        (
            4,
            json!({"operationId":operation,"after":SECOND_MACHINE,"limit":2,"stateFilter":"all"}),
            json!({"machines":[third_view],"next":null}),
        ),
        (
            5,
            json!({"operationId":operation,"stateFilter":"active"}),
            json!({"machines":[first_view, second_view],"next":null}),
        ),
        (
            6,
            json!({"operationId":operation,"stateFilter":"revoked"}),
            json!({"machines":[third_view],"next":null}),
        ),
        (
            7,
            json!({"operationId":operation}),
            json!({"machines":[first_view, second_view, third_view],"next":null}),
        ),
    ] {
        expect_call(
            socket,
            serial,
            organization,
            LIST_CALL,
            request,
            answered(organization, LIST_CALL, page),
        )
        .await?;
    }
    Ok(())
}

async fn check_allow_withdraw_reallow(
    host: &impl PersonLinkEdgeHost,
    socket: &mut WebSocket,
    workspace: &str,
) -> Result<()> {
    let organization = host.organization();
    let home = fresh_request_id(NOW_SECONDS)?;
    expect_created(
        &create(socket, organization, &home, MACHINE_ADMISSION_HOME, 29).await?,
        &home,
        MACHINE_ADMISSION_HOME,
    )?;
    let first = enroll(host, FIRST_MACHINE, &[&home]).await?;
    let second = enroll(host, SECOND_MACHINE, &[]).await?.enrollment;
    let other_workspace = fresh_request_id(NOW_SECONDS)?;
    expect_created(
        &create(
            socket,
            organization,
            &other_workspace,
            OTHER_WORKSPACE_NAME,
            30,
        )
        .await?,
        &other_workspace,
        OTHER_WORKSPACE_NAME,
    )?;
    let mut machine = MachineLink::open(
        host.public_client(),
        &host.person_url(organization),
        organization,
        FIRST_MACHINE,
        &first.enrollment,
        first.grant_expires_at,
        &home,
    )
    .await?;
    machine
        .expect(
            workspace,
            NotAllowed,
            "before the target workspace allowance",
        )
        .await?;
    let [allow, withdraw, reallow] = [
        fresh_request_id(NOW_SECONDS)?,
        fresh_request_id(NOW_SECONDS)?,
        fresh_request_id(NOW_SECONDS)?,
    ];
    let pair = Pair {
        organization,
        workspace,
        home: &home,
        enrollment: &first.enrollment,
        second: machine_view(SECOND_MACHINE, &second, 1, "active", vec![]),
    };
    pair.set(socket, 2, &allow, "active", applied(workspace, "active"))
        .await?;
    pair.expect_admission(host, socket, 3, "active").await?;
    machine
        .expect(workspace, Admitted, "after the allowance")
        .await?;
    // The same operation answers its first result and writes nothing more.
    pair.set(socket, 4, &allow, "active", applied(workspace, "active"))
        .await?;
    // The same operation id names one change only: another state, workspace,
    // machine, or all three at once, is refused and writes nothing.
    pair.set(socket, 5, &allow, "withdrawn", refused("conflict"))
        .await?;
    for (serial, machine_id, target, state) in [
        (11, FIRST_MACHINE, other_workspace.as_str(), "active"),
        (12, SECOND_MACHINE, workspace, "active"),
        (13, SECOND_MACHINE, other_workspace.as_str(), "withdrawn"),
    ] {
        set_call(
            socket,
            serial,
            organization,
            json!({"operationId":allow,"machineId":machine_id,"workspaceId":target,"state":state}),
            refused("conflict"),
        )
        .await?;
    }
    expect_rows(
        host,
        PERSON_ALLOWANCE_RECORDS,
        vec![change(&allow, workspace, "active", ALLOW)],
        "one allowance change after a replay and four conflicts",
    )
    .await?;
    pair.expect_admission(host, socket, 6, "active").await?;
    pair.set(
        socket,
        7,
        &withdraw,
        "withdrawn",
        applied(workspace, "withdrawn"),
    )
    .await?;
    pair.expect_admission(host, socket, 8, "withdrawn").await?;
    machine
        .expect(workspace, NotAllowed, "after the withdrawal")
        .await?;
    pair.set(socket, 9, &reallow, "active", applied(workspace, "active"))
        .await?;
    pair.expect_admission(host, socket, 10, "active").await?;
    machine
        .expect(workspace, Admitted, "after the allowance again")
        .await?;
    machine
        .expect(&other_workspace, NotAllowed, "in a workspace never allowed")
        .await?;
    expect_rows(
        host,
        PERSON_ALLOWANCE_RECORDS,
        vec![
            change(&allow, workspace, "active", ALLOW),
            change(&withdraw, workspace, "withdrawn", WITHDRAW),
            change(&reallow, workspace, "active", ALLOW),
        ],
        "one allowance change per applied operation",
    )
    .await?;
    expect_person_audit(socket, organization, workspace).await
}

/// The first machine's pair for the scenario's workspace; the second machine
/// stays enrolled with no allowance throughout.
struct Pair<'scenario> {
    organization: &'scenario str,
    workspace: &'scenario str,
    home: &'scenario str,
    enrollment: &'scenario str,
    second: Value,
}

impl Pair<'_> {
    async fn set(
        &self,
        socket: &mut WebSocket,
        serial: u16,
        operation: &str,
        state: &str,
        expected: Value,
    ) -> Result<()> {
        set_call(
            socket,
            serial,
            self.organization,
            json!({"operationId":operation,"machineId":FIRST_MACHINE,
                "workspaceId":self.workspace,"state":state}),
            expected,
        )
        .await
    }

    /// The stored pair, which machine admission reads, holds `state`, and the
    /// list names the workspace exactly while it is active.
    async fn expect_admission(
        &self,
        host: &impl PersonLinkEdgeHost,
        socket: &mut WebSocket,
        serial: u16,
        state: &str,
    ) -> Result<()> {
        let mut pairs = [(self.home, "active"), (self.workspace, state)];
        pairs.sort_unstable_by_key(|(workspace, _)| *workspace);
        expect_rows(
            host,
            STORED_PAIRS,
            pairs
                .iter()
                .map(|(workspace, standing)| json!([FIRST_MACHINE, workspace, standing]))
                .collect(),
            "the stored pair after the change",
        )
        .await?;
        let allowed = pairs
            .into_iter()
            .filter(|(_, standing)| *standing == "active")
            .map(|(workspace, standing)| {
                let name = if workspace == self.home {
                    MACHINE_ADMISSION_HOME
                } else {
                    WORKSPACE_NAME
                };
                allowance_with_name(workspace, name, standing)
            })
            .collect();
        expect_list(
            socket,
            self.organization,
            serial,
            json!([
                machine_view(FIRST_MACHINE, self.enrollment, 1, "active", allowed),
                self.second,
            ]),
        )
        .await
    }
}

/// Each change is one `machineAllowanceChanged` audit record whose origin
/// names the acting person and the permission checked.
async fn expect_person_audit(
    socket: &mut WebSocket,
    organization: &str,
    workspace: &str,
) -> Result<()> {
    let changes = audited_person_allowances(socket, 21, organization).await?;
    let expected = audited(&[
        (workspace, "active", ALLOW),
        (workspace, "withdrawn", WITHDRAW),
        (workspace, "active", ALLOW),
    ]);
    if changes != expected {
        return Err(format!("unexpected person allowance audit records: {changes:?}").into());
    }
    Ok(())
}
