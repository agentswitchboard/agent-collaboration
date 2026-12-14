//! Keep both original subscribers and their receiver epochs through repeated eviction.

use super::super::membership_fixture::update_member_role;
use super::feed_expectations::{expect_allowance, expect_grants, expect_membership};
use super::live_scene::LiveScene;
use super::{ColdTicketAuthorityHost, SECOND_NAME, admit, set_allowance};
use crate::ConformanceResult as Result;
use fleet_signin::ticket_authority::WorkspaceDenial;
use workspace_model::workspace_membership::WorkspaceRole;

pub async fn check_cold_central_rehydrates_open_feeds_across_eviction(
    host: &impl ColdTicketAuthorityHost,
) -> Result<()> {
    let mut scene = LiveScene::open(host, WorkspaceRole::WorkspaceManager).await?;
    let (first, second) = (scene.first_id()?, scene.second_id()?);
    let ticket = scene.issue(10).await?;
    let (router_sync, daemon_sync) = scene.subscribe_both().await?;
    for (feed, binding, label) in [
        (
            scene.router.feed(&router_sync)?,
            &scene.router_binding,
            "the Router before eviction",
        ),
        (
            scene.daemon.feed(&daemon_sync)?,
            &scene.daemon_binding,
            "the daemon before eviction",
        ),
    ] {
        expect_grants(
            &admit(host, feed, binding, &ticket.token).await?,
            &[&first, &second],
            &[],
            label,
        )?;
    }

    host.evict_central().await?;
    let before = host.heartbeat_witness_count().await?;
    scene.router.expect_platform_pong().await?;
    if host.heartbeat_witness_count().await? != before {
        return Err("the literal heartbeat woke Central".into());
    }
    // The daemon waits for an answered RPC on its original connection.
    let before_change = scene.issue(39).await?;
    update_member_role(
        &mut scene.managing,
        &scene.organization,
        &scene.first,
        WorkspaceRole::WorkspaceOperator,
        40,
    )
    .await?;
    let renewed = scene.issue(41).await?;
    for (socket, sync, binding, label) in [
        (
            &mut scene.router,
            &router_sync,
            &scene.router_binding,
            "Router",
        ),
        (
            &mut scene.daemon,
            &daemon_sync,
            &scene.daemon_binding,
            "daemon",
        ),
    ] {
        expect_membership(
            socket.next_push(sync).await?,
            &scene.member,
            &first,
            2,
            true,
            label,
        )?;
        let feed = socket.feed(sync)?;
        expect_grants(
            &admit(host, feed, binding, &before_change.token).await?,
            &[&second],
            &[(&first, WorkspaceDenial::EpochAdvanced)],
            label,
        )?;
        expect_grants(
            &admit(host, feed, binding, &renewed.token).await?,
            &[&first, &second],
            &[],
            label,
        )?;
    }

    host.evict_central().await?;
    set_allowance(
        &mut scene.managing,
        &scene.organization,
        &scene.second,
        SECOND_NAME,
        "withdrawn",
        42,
    )
    .await?;
    for (socket, sync, binding, label) in [
        (
            &mut scene.router,
            &router_sync,
            &scene.router_binding,
            "Router",
        ),
        (
            &mut scene.daemon,
            &daemon_sync,
            &scene.daemon_binding,
            "daemon",
        ),
    ] {
        expect_allowance(socket.next_push(sync).await?, &second, 2, false, label)?;
        expect_grants(
            &admit(host, socket.feed(sync)?, binding, &renewed.token).await?,
            &[&first],
            &[(&second, WorkspaceDenial::AllowanceAdvanced)],
            label,
        )?;
    }

    // No post-commit wake survives this eviction. The daemon must apply the push
    // before the first RPC answer, without a later write to prod the drain.
    host.hold_ticket_feed_wakes().await?;
    set_allowance(
        &mut scene.managing,
        &scene.organization,
        &scene.second,
        SECOND_NAME,
        "active",
        43,
    )
    .await?;
    host.evict_central().await?;
    let restored = scene.issue(44).await?;
    expect_grants(
        &admit(
            host,
            scene.daemon.feed(&daemon_sync)?,
            &scene.daemon_binding,
            &restored.token,
        )
        .await?,
        &[&first, &second],
        &[],
        "daemon at first answer",
    )?;
    for (socket, sync, label) in [
        (&mut scene.router, &router_sync, "Router"),
        (&mut scene.daemon, &daemon_sync, "daemon"),
    ] {
        expect_allowance(socket.next_push(sync).await?, &second, 3, true, label)?;
    }
    Ok(())
}
