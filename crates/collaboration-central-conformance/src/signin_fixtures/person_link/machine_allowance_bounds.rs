//! What an allowance answer promises across repeats, and how many workspaces
//! one machine may use, over the real person socket on both hosts.

use super::super::{NOW_SECONDS, OWNER, fresh_request_id};
use super::create_workspace::{create, expect_created};
use super::edge_host::PersonLinkEdgeHost;
use super::machine_management_fixture::{
    ALLOW, FIRST_MACHINE, LIST_CALL, PAIR_COUNTS, PERSON_ALLOWANCE_RECORDS, STORED_PAIRS, WITHDRAW,
    applied, audited, audited_person_allowances, change, enroll, expect_rows, receipt, refused,
    set_call,
};
use super::organization_reads::call_reply;
use crate::ConformanceResult as Result;
use central_link_protocol::person_link_rpc::MAX_ACTIVE_ALLOWANCES_PER_MACHINE;
use reqwest_websocket::WebSocket;
use serde_json::{Value, json};
use std::time::Duration;

const NOW_MILLIS: i64 = NOW_SECONDS * 1000;
const RENAMED: &str = "Machine management renamed workspace";
const OTHER_WORKSPACE_NAME: &str = "Machine management workspace over the limit";
/// Central's bound on the workspaces one machine may use at once.
const ALLOWANCE_LIMIT: u64 = 512;

/// Adds `ALLOWANCE_LIMIT - 1` active workspaces beside `?1`, named and timed
/// like it, so the machine allowed into `?1` reaches the limit.
const SEED_WORKSPACES: &str = "WITH RECURSIVE seeded(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM seeded WHERE n < 511) INSERT INTO directory_workspaces (workspace_id, name, description, state, created_at, updated_at) SELECT printf('019f0000-0000-7000-8000-%012x', 1048576 + n), printf('Seeded workspace %03d', n), '', 'active', source.created_at, source.updated_at FROM seeded, (SELECT created_at, updated_at FROM directory_workspaces WHERE workspace_id = ?1) AS source";
const SEED_ALLOWANCES: &str = "WITH RECURSIVE seeded(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM seeded WHERE n < 511) INSERT INTO login_machine_allowances (allowance_id, machine_id, workspace_id, state, change_request_id, change_origin, created_at, updated_at) SELECT printf('019f0000-0000-7000-9000-%012x', n), source.machine_id, printf('019f0000-0000-7000-8000-%012x', 1048576 + n), 'active', source.change_request_id, source.change_origin, source.created_at, source.updated_at FROM seeded, (SELECT machine_id, change_request_id, change_origin, created_at, updated_at FROM login_machine_allowances WHERE workspace_id = ?1) AS source";

fn allow_call(operation: &str, workspace: &str, state: &str) -> Value {
    json!({"operationId":operation,"machineId":FIRST_MACHINE,"workspaceId":workspace,"state":state})
}

/// The operation's receipt fields replay unchanged after a rename; the name
/// is read live. A new operation on the same pair answers its own time.
pub(super) async fn check_renamed_workspace_replay(
    host: &impl PersonLinkEdgeHost,
    socket: &mut WebSocket,
    workspace: &str,
) -> Result<()> {
    let organization = host.organization();
    enroll(host, FIRST_MACHINE, &[]).await?;
    let [first, second] = [
        fresh_request_id(NOW_SECONDS)?,
        fresh_request_id(NOW_SECONDS)?,
    ];
    set_call(
        socket,
        2,
        organization,
        allow_call(&first, workspace, "active"),
        applied(workspace, "active"),
    )
    .await?;
    host.advance(Duration::from_secs(30)).await?;
    host.execute(
        "UPDATE directory_workspaces SET name=?2 WHERE workspace_id=?1",
        &[workspace, RENAMED],
    )
    .await?;
    let renamed = |updated_at: i64| {
        json!({"result":"applied","allowance":{"workspaceId":workspace,"workspaceName":RENAMED,
            "state":"active","updatedAtMillis":updated_at}})
    };

    // The repeat keeps the first answer's id, state and time.
    set_call(
        socket,
        3,
        organization,
        allow_call(&first, workspace, "active"),
        renamed(NOW_MILLIS),
    )
    .await?;
    expect_rows(
        host,
        PERSON_ALLOWANCE_RECORDS,
        vec![change(&first, workspace, "active", ALLOW)],
        "a repeat after a rename writes nothing",
    )
    .await?;
    // A new operation on the same pair answers when it was confirmed.
    set_call(
        socket,
        4,
        organization,
        allow_call(&second, workspace, "active"),
        renamed(NOW_MILLIS + 30_000),
    )
    .await?;
    expect_rows(
        host,
        PERSON_ALLOWANCE_RECORDS,
        vec![
            change(&first, workspace, "active", ALLOW),
            receipt(&second, workspace, "active", ALLOW),
        ],
        "a new operation on an active pair leaves its receipt",
    )
    .await?;
    expect_rows(
        host,
        STORED_PAIRS,
        vec![json!([FIRST_MACHINE, workspace, "active"])],
        "the pair after the repeats",
    )
    .await
}

/// At the limit, one more allowance is refused and stores nothing; an
/// allowance the machine already has is confirmed, a withdrawal is applied,
/// and then the next allowance fits. A new approval that would add one more is
/// not permitted, and the full machine still lists on one page.
pub(super) async fn check_allowance_limit(
    host: &impl PersonLinkEdgeHost,
    socket: &mut WebSocket,
    workspace: &str,
) -> Result<()> {
    if usize::try_from(ALLOWANCE_LIMIT)? != MAX_ACTIVE_ALLOWANCES_PER_MACHINE {
        return Err("the seeding statements assume Central's allowance limit".into());
    }
    let organization = host.organization();
    enroll(host, FIRST_MACHINE, &[workspace]).await?;
    let other = fresh_request_id(NOW_SECONDS)?;
    expect_created(
        &create(socket, organization, &other, OTHER_WORKSPACE_NAME, 2).await?,
        &other,
        OTHER_WORKSPACE_NAME,
    )?;
    host.execute_changing(SEED_WORKSPACES, &[workspace], ALLOWANCE_LIMIT - 1)
        .await?;
    host.execute_changing(SEED_ALLOWANCES, &[workspace], ALLOWANCE_LIMIT - 1)
        .await?;
    let counts = |stored: u64, active: u64| vec![json!([stored, active])];
    expect_rows(
        host,
        PAIR_COUNTS,
        counts(ALLOWANCE_LIMIT, ALLOWANCE_LIMIT),
        "seeded",
    )
    .await?;
    let [over, kept, withdrawn, allowed] = [
        fresh_request_id(NOW_SECONDS)?,
        fresh_request_id(NOW_SECONDS)?,
        fresh_request_id(NOW_SECONDS)?,
        fresh_request_id(NOW_SECONDS)?,
    ];

    set_call(
        socket,
        3,
        organization,
        allow_call(&over, &other, "active"),
        refused("allowanceLimitReached"),
    )
    .await?;
    expect_rows(
        host,
        PERSON_ALLOWANCE_RECORDS,
        vec![],
        "refused at the limit",
    )
    .await?;
    expect_rows(
        host,
        PAIR_COUNTS,
        counts(ALLOWANCE_LIMIT, ALLOWANCE_LIMIT),
        "refused at the limit",
    )
    .await?;
    set_call(
        socket,
        4,
        organization,
        allow_call(&kept, workspace, "active"),
        applied(workspace, "active"),
    )
    .await?;
    set_call(
        socket,
        5,
        organization,
        allow_call(&withdrawn, workspace, "withdrawn"),
        applied(workspace, "withdrawn"),
    )
    .await?;
    expect_rows(
        host,
        PAIR_COUNTS,
        counts(ALLOWANCE_LIMIT, ALLOWANCE_LIMIT - 1),
        "after a withdrawal",
    )
    .await?;
    set_call(
        socket,
        6,
        organization,
        allow_call(&allowed, &other, "active"),
        json!({"result":"applied","allowance":{"workspaceId":other,
            "workspaceName":OTHER_WORKSPACE_NAME,"state":"active","updatedAtMillis":NOW_MILLIS}}),
    )
    .await?;
    expect_rows(
        host,
        PAIR_COUNTS,
        counts(ALLOWANCE_LIMIT + 1, ALLOWANCE_LIMIT),
        "back at the limit",
    )
    .await?;
    expect_rows(
        host,
        PERSON_ALLOWANCE_RECORDS,
        vec![
            receipt(&kept, workspace, "active", ALLOW),
            change(&withdrawn, workspace, "withdrawn", WITHDRAW),
            change(&allowed, &other, "active", ALLOW),
        ],
        "one record per applied operation",
    )
    .await?;
    // A new approval naming the withdrawn workspace would make a 513th.
    let (status, body) = host
        .post(
            "/internal/device-login-decisions",
            &json!({"organizationId":organization,"approver":OWNER,
                "permissionChecked":"machine:enroll","requestId":fresh_request_id(NOW_SECONDS)?,
                "machineId":FIRST_MACHINE,"label":"Managed machine 01",
                "allowedWorkspaces":[workspace, other],
                "approverSecondFactorAt":NOW_SECONDS-60,"codeExpiresAt":NOW_SECONDS+600}),
        )
        .await?;
    let decision: Value = serde_json::from_slice(&body)?;
    if status != 200 || decision != json!({"result":"refused","reason":{"kind":"notPermitted"}}) {
        return Err(format!("an approval past the limit was not refused: {decision}").into());
    }
    expect_rows(
        host,
        PAIR_COUNTS,
        counts(ALLOWANCE_LIMIT + 1, ALLOWANCE_LIMIT),
        "an approval past the limit",
    )
    .await?;
    // Only the first enrollment's approval is stored.
    expect_rows(
        host,
        "SELECT json_array(count(*)) FROM login_machine_approvals",
        vec![json!([1])],
        "an approval past the limit",
    )
    .await?;
    let page = call_reply(
        socket,
        7,
        organization,
        LIST_CALL,
        json!({"operationId":fresh_request_id(NOW_SECONDS)?}),
    )
    .await?;
    let listed = page
        .pointer("/machines/0/allowedWorkspaces")
        .and_then(Value::as_array)
        .map(Vec::len);
    if listed != Some(512) || page.get("next") != Some(&Value::Null) {
        return Err(format!("the full machine did not list on one page: {listed:?}").into());
    }
    let shown = audited_person_allowances(socket, 8, organization).await?;
    let expected = audited(&[
        (workspace, "withdrawn", WITHDRAW),
        (&other, "active", ALLOW),
    ]);
    if shown != expected {
        return Err(format!("the audit feed shows {shown:?}, expected {expected:?}").into());
    }
    Ok(())
}
