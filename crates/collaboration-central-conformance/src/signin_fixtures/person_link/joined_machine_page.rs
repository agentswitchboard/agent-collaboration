//! A person who cannot discover every workspace lists the organization's
//! machines over the real person link (`data-and-access-spec` DA-R1;
//! `workspace-collaboration/DEL-04` V5). Machines and allowances in workspaces
//! the person has not joined are dropped before the page's limit and before
//! its body is sized, so they never shorten a page or move its cursor.
//!
//! The unjoined allowances are made large: 511 hidden workspaces, each named
//! at the 256-byte name bound, allowed to every visible machine. Counted, they
//! would push the member's one-page list past `MACHINE_PAGE_BODY_BUDGET_BYTES`;
//! the Owner, who discovers every workspace, sees that budget cut the page.

use super::super::{NOW_SECONDS, Person, fresh_request_id};
use super::create_workspace::{create, expect_created};
use super::edge_host::{PersonLinkEdgeHost, install_owner_floors};
use super::machine_management_fixture::{
    LIST_CALL, WORKSPACE_NAME, allowance, enroll, machine_view, manager, open,
};
use super::membership_fixture::{add_member_as_operator, install_member_floor};
use super::organization_reads::call_reply;
use crate::ConformanceResult as Result;
use central_link_protocol::person_link_rpc::MACHINE_PAGE_BODY_BUDGET_BYTES;
use reqwest_websocket::WebSocket;
use serde_json::{Value, json};

/// How many unjoined workspaces each visible machine is also allowed into:
/// one short of the per-machine allowance bound, beside the joined one.
const HIDDEN_WORKSPACES: u64 = 511;
/// The first hidden workspace, which every hidden-only machine is allowed into.
const FIRST_HIDDEN_WORKSPACE: &str = "019f0000-0000-7000-8000-000000200001";
/// `Hidden workspace NNN ` is 21 bytes; the pad brings each name to 256.
const HIDDEN_NAME_PAD_BYTES: usize = 256 - 21;

const SEED_HIDDEN_WORKSPACES: &str = "WITH RECURSIVE seeded(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM seeded WHERE n < 511) INSERT INTO directory_workspaces (workspace_id, name, description, state, created_at, updated_at) SELECT printf('019f0000-0000-7000-8000-%012x', 2097152 + n), printf('Hidden workspace %03d ', n) || ?2, '', 'active', source.created_at, source.updated_at FROM seeded, (SELECT created_at, updated_at FROM directory_workspaces WHERE workspace_id = ?1) AS source";
/// Allows machine `?2` into every hidden workspace, timed like its joined
/// allowance in `?1`; `?3` keeps each machine's allowance ids apart.
const SEED_HIDDEN_ALLOWANCES: &str = "WITH RECURSIVE seeded(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM seeded WHERE n < 511) INSERT INTO login_machine_allowances (allowance_id, machine_id, workspace_id, state, change_request_id, change_origin, created_at, updated_at) SELECT printf('019f0000-0000-7000-9%s-%012x', ?3, n), source.machine_id, printf('019f0000-0000-7000-8000-%012x', 2097152 + n), 'active', source.change_request_id, source.change_origin, source.created_at, source.updated_at FROM seeded, (SELECT machine_id, change_request_id, change_origin, created_at, updated_at FROM login_machine_allowances WHERE workspace_id = ?1 AND machine_id = ?2) AS source";

/// Whether a machine reaches the member's joined workspace.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reach {
    /// Allowed into the joined workspace and every hidden one.
    Joined,
    /// Allowed only into the first hidden workspace.
    HiddenOnly,
}

/// Machines in id order; hidden-only machines sit between visible ones and
/// after the last, where a counted lookahead would leave a cursor behind.
const MACHINES: [(&str, Reach); 11] = [
    ("019f0000-0000-7000-8000-00000000fb01", Reach::Joined),
    ("019f0000-0000-7000-8000-00000000fb02", Reach::HiddenOnly),
    ("019f0000-0000-7000-8000-00000000fb03", Reach::Joined),
    ("019f0000-0000-7000-8000-00000000fb04", Reach::HiddenOnly),
    ("019f0000-0000-7000-8000-00000000fb05", Reach::Joined),
    ("019f0000-0000-7000-8000-00000000fb06", Reach::Joined),
    ("019f0000-0000-7000-8000-00000000fb07", Reach::HiddenOnly),
    ("019f0000-0000-7000-8000-00000000fb08", Reach::Joined),
    ("019f0000-0000-7000-8000-00000000fb09", Reach::Joined),
    ("019f0000-0000-7000-8000-00000000fb10", Reach::Joined),
    ("019f0000-0000-7000-8000-00000000fb11", Reach::HiddenOnly),
];

/// The member's machine pages hold exactly the machines allowed into their
/// joined workspace, each with only that allowance: a page of three moves
/// its cursor past visible machines only and ends without a trailing cursor,
/// and the default page carries all seven with no cursor although the same
/// machines with their hidden allowances would not fit one page.
pub async fn check_joined_machine_page_hides_unjoined_allowances_before_limit_and_budget(
    host: &impl PersonLinkEdgeHost,
) -> Result<()> {
    host.stamp_organization().await?;
    install_owner_floors(host).await?;
    install_member_floor(host).await?;
    let organization = host.organization();
    let mut owner = open(host, &manager(organization)?).await?;
    let joined = fresh_request_id(NOW_SECONDS)?;
    expect_created(
        &create(&mut owner, organization, &joined, WORKSPACE_NAME, 1).await?,
        &joined,
        WORKSPACE_NAME,
    )?;
    add_member_as_operator(&mut owner, organization, &joined, 0x00fb_0002).await?;
    host.execute_changing(
        SEED_HIDDEN_WORKSPACES,
        &[&joined, &"x".repeat(HIDDEN_NAME_PAD_BYTES)],
        HIDDEN_WORKSPACES,
    )
    .await?;
    let mut visible = Vec::new();
    for (machine, reach) in MACHINES {
        if reach == Reach::HiddenOnly {
            enroll(host, machine, &[FIRST_HIDDEN_WORKSPACE]).await?;
            continue;
        }
        let enrollment = enroll(host, machine, &[&joined]).await?.enrollment;
        let tag = machine.get(machine.len() - 3..).ok_or("machine tag")?;
        host.execute_changing(
            SEED_HIDDEN_ALLOWANCES,
            &[&joined, machine, tag],
            HIDDEN_WORKSPACES,
        )
        .await?;
        visible.push(machine_view(
            machine,
            &enrollment,
            1,
            "active",
            vec![allowance(&joined, "active")],
        ));
    }

    // The Owner sees every machine with every allowance: the budget ends the
    // first page after five fully allowed machines.
    let (owner_first, owner_next) = machine_page(&mut owner, organization, None, 100, 3).await?;
    let ids = |machines: &[Value]| -> Vec<Value> {
        machines
            .iter()
            .map(|machine| machine["machineId"].clone())
            .collect()
    };
    let owner_ids = ids(&owner_first);
    if owner_ids
        != MACHINES[..8]
            .iter()
            .map(|(id, _)| json!(id))
            .collect::<Vec<_>>()
        || owner_next != json!(MACHINES[7].0)
    {
        return Err(format!(
            "the Owner's first page was not cut by the budget: {owner_ids:?}, next {owner_next}"
        )
        .into());
    }
    let (owner_rest, owner_end) =
        machine_page(&mut owner, organization, MACHINES[7].0.into(), 100, 4).await?;
    if ids(&owner_rest)
        != MACHINES[8..]
            .iter()
            .map(|(id, _)| json!(id))
            .collect::<Vec<_>>()
        || owner_end != Value::Null
    {
        return Err(format!(
            "the Owner's last page: {}, next {owner_end}",
            summary(&owner_rest)
        )
        .into());
    }
    // The premise: the member's machines with their hidden allowances, as the
    // Owner sees them, are more than one page may carry.
    let with_hidden: Vec<Value> = owner_first
        .into_iter()
        .chain(owner_rest)
        .filter(|machine| {
            visible
                .iter()
                .any(|shown| shown["machineId"] == machine["machineId"])
        })
        .collect();
    let counted = serde_json::to_vec(&json!({"machines":with_hidden,"next":null}))?.len();
    if with_hidden.len() != visible.len() || counted <= MACHINE_PAGE_BODY_BUDGET_BYTES {
        return Err(
            format!("the hidden allowances do not overflow the budget: {counted} bytes").into(),
        );
    }
    drop(owner);

    let mut member = open(host, &Person::member(organization, NOW_SECONDS)?).await?;
    // One default page: all seven, only the joined allowance, no cursor.
    let whole = machine_page(&mut member, organization, None, 100, 5).await?;
    if whole != (visible.clone(), Value::Null) {
        return Err(format!(
            "the member's whole page: {}, next {}",
            summary(&whole.0),
            whole.1
        )
        .into());
    }
    // Pages of three over visible machines only; the walk ends at the last.
    let (first_three, rest) = visible
        .split_at_checked(3)
        .ok_or("seven visible machines")?;
    let (second_three, last) = rest.split_at_checked(3).ok_or("seven visible machines")?;
    let expected = [
        (None, first_three, json!(MACHINES[4].0)),
        (Some(MACHINES[4].0), second_three, json!(MACHINES[8].0)),
        (Some(MACHINES[8].0), last, Value::Null),
    ];
    let mut walked = Vec::new();
    for ((after, machines, next), serial) in expected.into_iter().zip(6..) {
        let page = machine_page(&mut member, organization, after, 3, serial).await?;
        if page != (machines.to_vec(), next.clone()) {
            return Err(format!(
                "member page after {after:?}: {}, next {}; expected next {next}",
                summary(&page.0),
                page.1
            )
            .into());
        }
        walked.extend(page.0);
    }
    if walked != visible {
        return Err("the member's walk skipped or repeated a machine".into());
    }
    Ok(())
}

/// Each listed machine as its id and how many allowances it carries, so a
/// failure names the page's shape without printing every hidden name.
fn summary(machines: &[Value]) -> String {
    let shapes: Vec<String> = machines
        .iter()
        .map(|machine| {
            let allowances = machine["allowedWorkspaces"].as_array().map_or(0, Vec::len);
            format!("{}x{allowances}", machine["machineId"])
        })
        .collect();
    shapes.join(", ")
}

/// One answered machine page: its machines and its `next` cursor.
async fn machine_page(
    socket: &mut WebSocket,
    organization: &str,
    after: Option<&str>,
    limit: u16,
    serial: u16,
) -> Result<(Vec<Value>, Value)> {
    let page = call_reply(
        socket,
        serial,
        organization,
        LIST_CALL,
        json!({"operationId":fresh_request_id(NOW_SECONDS)?,"after":after,"limit":limit,"stateFilter":"all"}),
    )
    .await?;
    let machines = page
        .get("machines")
        .and_then(Value::as_array)
        .ok_or_else(|| format!("no machines on the page: {page}"))?
        .clone();
    Ok((
        machines,
        page.get("next").cloned().ok_or("no next on the page")?,
    ))
}
