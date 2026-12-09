//! A change committed while a session opens, between its snapshot and its catch-up, with the
//! change's own wake held back (`sessions/DEL-23`, plan §3 delayed-notification proof), on a
//! Router's machine feed and then on a daemon's person feed.
//!
//! Each time the session is held after reading its snapshot and every post-commit wake is
//! held; the Manager changes the Member's role in the first workspace, which commits a new
//! workspace epoch to the durable log; then the session finishes. The catch-up carries the
//! change before `Ready`, so the very first read after `Ready` already refuses the ticket in
//! that workspace while it still reads the other. An unrelated commit follows; then the held
//! wake is released, and a later change is the next push: the held wake sent nothing twice and
//! the unrelated commit sent nothing at all. The role changes are the real Manager → Operator
//! demotion and its reverse: the demotion advances the epoch and keeps the Operator a reader.

use super::super::create_workspace::{create, expect_created};
use super::super::membership_fixture::update_member_role;
use super::feed_expectations::{expect_allowance, expect_grants, expect_membership};
use super::live_scene::{LiveScene, subscribe_across};
use super::{SECOND_NAME, TicketAuthorityHost, admit, set_allowance};
use crate::ConformanceResult as Result;
use crate::signin_fixtures::{NOW_SECONDS, fresh_request_id};
use fleet_signin::ticket_authority::{TicketAdmissionRefusal, WorkspaceDenial};
use workspace_model::workspace_membership::WorkspaceRole;

/// A workspace whose creation commits to the log and is in neither subscriber's scope.
async fn create_unrelated(scene: &mut LiveScene, name: &str, serial: u16) -> Result<()> {
    let workspace = fresh_request_id(NOW_SECONDS)?;
    expect_created(
        &create(
            &mut scene.managing,
            &scene.organization,
            &workspace,
            name,
            serial,
        )
        .await?,
        &workspace,
        name,
    )
}

pub async fn check_ticket_feed_catch_up_carries_a_change_whose_wake_is_held(
    host: &impl TicketAuthorityHost,
) -> Result<()> {
    let mut scene = LiveScene::open(host, WorkspaceRole::WorkspaceManager).await?;
    let (first, second) = (scene.first_id()?, scene.second_id()?);
    let ticket = scene.issue(10).await?;

    // The Router's session opens across the Manager → Operator demotion in the first workspace.
    let router_sync = subscribe_across(
        host,
        &mut scene.router,
        &scene.machine,
        update_member_role(
            &mut scene.managing,
            &scene.organization,
            &scene.first,
            WorkspaceRole::WorkspaceOperator,
            30,
        ),
    )
    .await?;
    let first_read = admit(
        host,
        scene.router.feed(&router_sync)?,
        &scene.router_binding,
        &ticket.token,
    )
    .await?;
    expect_grants(
        &first_read,
        &[&second],
        &[(&first, WorkspaceDenial::EpochAdvanced)],
        "the Router's first read after Ready",
    )?;
    expect_membership(
        scene.router.next_push(&router_sync).await?,
        &scene.member,
        &first,
        2,
        true,
        "the Router's catch-up before Ready",
    )?;
    create_unrelated(&mut scene, "Ticket workspace C", 31).await?;
    host.release_ticket_feed_wakes().await?;
    set_allowance(
        &mut scene.managing,
        &scene.organization,
        &scene.second,
        SECOND_NAME,
        "withdrawn",
        32,
    )
    .await?;
    expect_allowance(
        scene.router.next_push(&router_sync).await?,
        &second,
        2,
        false,
        "the Router's next push after the held wake",
    )?;
    // The demoted Operator still reads: a ticket issued now admits the first workspace.
    let operator_ticket = scene.issue(33).await?;
    expect_grants(
        &admit(
            host,
            scene.router.feed(&router_sync)?,
            &scene.router_binding,
            &operator_ticket.token,
        )
        .await?,
        &[&first],
        &[],
        "the Operator's ticket on the Router",
    )?;

    // The daemon's session opens across the Member's promotion back to Manager.
    let daemon_sync = subscribe_across(
        host,
        &mut scene.daemon,
        &scene.machine,
        update_member_role(
            &mut scene.managing,
            &scene.organization,
            &scene.first,
            WorkspaceRole::WorkspaceManager,
            34,
        ),
    )
    .await?;
    match admit(
        host,
        scene.daemon.feed(&daemon_sync)?,
        &scene.daemon_binding,
        &operator_ticket.token,
    )
    .await
    {
        Err(TicketAdmissionRefusal::NoAdmissibleWorkspace { denied })
            if denied == vec![(first.clone(), WorkspaceDenial::EpochAdvanced)] => {}
        other => {
            return Err(format!(
                "the daemon's first read after Ready admitted a pre-promotion ticket: {other:?}"
            )
            .into());
        }
    }
    expect_membership(
        scene.daemon.next_push(&daemon_sync).await?,
        &scene.member,
        &first,
        3,
        true,
        "the daemon's catch-up before Ready",
    )?;
    create_unrelated(&mut scene, "Ticket workspace D", 35).await?;
    host.release_ticket_feed_wakes().await?;
    set_allowance(
        &mut scene.managing,
        &scene.organization,
        &scene.second,
        SECOND_NAME,
        "active",
        36,
    )
    .await?;
    expect_allowance(
        scene.daemon.next_push(&daemon_sync).await?,
        &second,
        3,
        true,
        "the daemon's next push after the held wake",
    )?;
    // The Router, whose wake was held as well, receives the promotion once, then the allowance.
    expect_membership(
        scene.router.next_push(&router_sync).await?,
        &scene.member,
        &first,
        3,
        true,
        "the Router's push of the promotion",
    )?;
    expect_allowance(
        scene.router.next_push(&router_sync).await?,
        &second,
        3,
        true,
        "the Router's push after the promotion",
    )?;

    // Both feeds are cleanly ready: a ticket issued now admits both workspaces on each.
    let renewed = scene.issue(37).await?;
    for (feed, binding, label) in [
        (
            scene.router.feed(&router_sync)?,
            &scene.router_binding,
            "the Router",
        ),
        (
            scene.daemon.feed(&daemon_sync)?,
            &scene.daemon_binding,
            "the daemon",
        ),
    ] {
        expect_grants(
            &admit(host, feed, binding, &renewed.token).await?,
            &[&first, &second],
            &[],
            label,
        )?;
    }
    Ok(())
}
