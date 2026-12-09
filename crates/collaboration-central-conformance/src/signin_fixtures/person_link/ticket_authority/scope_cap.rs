//! Central refuses a ticket whose readable scope is wider than one ticket may carry, and never
//! truncates it (`sessions/DEL-23`, PQ contract §2: at most 160 workspaces per ticket).
//!
//! Everything goes through Central's real paths. The Manager creates 161 workspaces and adds
//! the Member to each as an operator. The machine is enrolled into the first 100, the most one
//! enrollment carries, and allowed into the other 61 one at a time. Asked for every readable
//! workspace, Central answers `WorkspaceScopeTooWide` with the exact count. Asked for an
//! explicit pair of them, it issues a signed ticket that the Router's receiver admits for
//! exactly those two. Once one allowance is withdrawn, the same unselected request issues all
//! 160: the cap is the refusal's only cause.

use super::super::super::{NOW_SECONDS, Person, fresh_request_id};
use super::super::create_workspace::{create, expect_created};
use super::super::edge_host::install_owner_floors;
use super::super::machine_management_fixture::{FIRST_MACHINE, enroll, manager, open};
use super::super::membership_fixture::{add_member_as_operator, install_member_floor};
use super::feed_expectations::{expect_grants, sorted};
use super::{
    TicketAuthorityHost, admit, correlation, daemon_link, issued, ready, router_link, set_allowance,
};
use crate::ConformanceResult as Result;
use central_link_protocol::person_link_rpc::{
    IssueMachineCapabilityTicket, IssueMachineCapabilityTicketRefusal,
    IssueMachineCapabilityTicketResult, MAX_WORKSPACES_PER_TICKET,
};
use fleet_signin::ticket_authority::FeedBinding;
use workspace_ids::{MachineId, WorkspaceId};

/// One more readable workspace than a ticket may carry.
const READABLE: u16 = MAX_WORKSPACES_PER_TICKET + 1;
/// The most workspaces one enrollment approval allows the machine into.
const ENROLLED: usize = 100;

fn name(index: u16) -> String {
    format!("Scope workspace {index}")
}

pub async fn check_ticket_issuance_refuses_a_scope_wider_than_one_ticket(
    host: &impl TicketAuthorityHost,
) -> Result<()> {
    host.stamp_organization().await?;
    install_owner_floors(host).await?;
    install_member_floor(host).await?;
    let organization = host.organization().to_owned();
    host.activate_ticket_signing_key().await?;
    let mut managing = open(host, &manager(&organization)?).await?;
    let mut workspaces = Vec::new();
    for index in 1..=READABLE {
        let workspace = fresh_request_id(NOW_SECONDS)?;
        expect_created(
            &create(
                &mut managing,
                &organization,
                &workspace,
                &name(index),
                1000 + index,
            )
            .await?,
            &workspace,
            &name(index),
        )?;
        add_member_as_operator(
            &mut managing,
            &organization,
            &workspace,
            u32::from(2000 + index),
        )
        .await?;
        workspaces.push(workspace);
    }
    let first_hundred: Vec<&str> = workspaces
        .iter()
        .take(ENROLLED)
        .map(String::as_str)
        .collect();
    let enrolled = enroll(host, FIRST_MACHINE, &first_hundred).await?;
    let (Some(first), Some(last)) = (workspaces.first(), workspaces.last()) else {
        return Err("no workspace was created".into());
    };
    for (index, workspace) in (1..=READABLE).zip(&workspaces).skip(ENROLLED) {
        set_allowance(
            &mut managing,
            &organization,
            workspace,
            &name(index),
            "active",
            3000 + index,
        )
        .await?;
    }
    let machine: MachineId = FIRST_MACHINE.parse()?;
    let mut member = daemon_link(host, &Person::member(&organization, NOW_SECONDS)?).await?;
    let ask = async |member: &mut super::feed_socket::FeedSocket,
                     serial: u16,
                     workspace_ids: Option<Vec<WorkspaceId>>| {
        member
            .issue(
                &organization,
                &correlation(serial)?,
                IssueMachineCapabilityTicket {
                    machine_id: machine.clone(),
                    workspace_ids,
                },
            )
            .await
    };

    // Every readable workspace: refused whole, with the exact count, never truncated.
    let everything = ask(&mut member, 10, None).await?;
    let too_wide = IssueMachineCapabilityTicketResult::Refused {
        reason: IssueMachineCapabilityTicketRefusal::WorkspaceScopeTooWide {
            readable_count: u32::from(READABLE),
            max_per_ticket: MAX_WORKSPACES_PER_TICKET,
        },
    };
    if everything != too_wide {
        let answered = match &everything {
            IssueMachineCapabilityTicketResult::Issued { ticket } => {
                format!("a ticket for {} workspaces", ticket.workspace_ids.len())
            }
            IssueMachineCapabilityTicketResult::Refused { reason } => format!("{reason:?}"),
        };
        return Err(format!(
            "a {READABLE}-workspace scope was answered with {answered}, expected {too_wide:?}"
        )
        .into());
    }

    // An explicit pair out of the 161: a signed ticket the Router's receiver admits for both.
    let pair: [WorkspaceId; 2] = [first.parse()?, last.parse()?];
    let ticket = issued(ask(&mut member, 11, Some(pair.to_vec())).await?)?;
    if sorted(ticket.workspace_ids.clone()) != sorted(pair.to_vec()) {
        return Err(format!("the pair's ticket names {:?}", ticket.workspace_ids).into());
    }
    let mut router = router_link(host, FIRST_MACHINE, &enrolled).await?;
    let router_sync = ready(router.subscribe(&machine).await?)?;
    expect_grants(
        &admit(
            host,
            router.feed(&router_sync)?,
            &FeedBinding::router(&organization, &machine)?,
            &ticket.token,
        )
        .await?,
        &pair.iter().collect::<Vec<_>>(),
        &[],
        "the pair's ticket on the Router",
    )?;

    // At exactly the cap, the same unselected request issues every readable workspace.
    set_allowance(
        &mut managing,
        &organization,
        last,
        &name(READABLE),
        "withdrawn",
        3500,
    )
    .await?;
    let at_cap = issued(ask(&mut member, 12, None).await?)?;
    let expected: Vec<WorkspaceId> = workspaces
        .iter()
        .take(usize::from(MAX_WORKSPACES_PER_TICKET))
        .map(|workspace| workspace.parse())
        .collect::<std::result::Result<_, _>>()?;
    if sorted(at_cap.workspace_ids) != sorted(expected) {
        return Err("a 160-workspace scope did not issue all 160 workspaces".into());
    }
    Ok(())
}
