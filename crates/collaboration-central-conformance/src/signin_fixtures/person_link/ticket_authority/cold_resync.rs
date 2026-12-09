//! Central evicted from memory under open feeds (`sessions/DEL-23`, plan §3): its sessions live
//! in memory beside their sockets, and the sockets outlive the eviction. The next event starts
//! Central cold; before that event commits anything, Central closes every socket a session was
//! open on, so no subscriber can miss a change its lost session never saw. Here that event is
//! the Manager → Operator demotion: the Router's and the daemon's links close as unavailable,
//! their receivers refuse every ticket, and fresh links resync to a snapshot that holds the
//! demotion.

use super::super::membership_fixture::update_member_role;
use super::feed_expectations::expect_grants;
use super::live_scene::LiveScene;
use super::{ColdTicketAuthorityHost, admit};
use crate::ConformanceResult as Result;
use fleet_signin::ticket_authority::{TicketAdmissionRefusal, WorkspaceDenial};
use workspace_model::workspace_membership::WorkspaceRole;

/// The close a subscriber resyncs after.
const FEED_LOST: u16 = 1011;

pub async fn check_cold_central_closes_open_feeds_and_a_resync_restores_them(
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
    update_member_role(
        &mut scene.managing,
        &scene.organization,
        &scene.first,
        WorkspaceRole::WorkspaceOperator,
        40,
    )
    .await?;
    for (code, label) in [
        (scene.router.closed().await?, "the Router's link"),
        (scene.daemon.closed().await?, "the daemon's link"),
    ] {
        if code != FEED_LOST {
            return Err(format!("{label} closed with {code}, expected {FEED_LOST}").into());
        }
    }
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
        let refused = admit(host, feed, binding, &ticket.token).await;
        if refused.as_ref().err() != Some(&TicketAdmissionRefusal::AuthorityUnavailable) {
            return Err(format!("{label} admitted with its link closed: {refused:?}").into());
        }
    }

    scene.reconnect(host).await?;
    let (router_sync, daemon_sync) = scene.subscribe_both().await?;
    for (feed, binding, label) in [
        (
            scene.router.feed(&router_sync)?,
            &scene.router_binding,
            "the resynced Router",
        ),
        (
            scene.daemon.feed(&daemon_sync)?,
            &scene.daemon_binding,
            "the resynced daemon",
        ),
    ] {
        expect_grants(
            &admit(host, feed, binding, &ticket.token).await?,
            &[&second],
            &[(&first, WorkspaceDenial::EpochAdvanced)],
            label,
        )?;
    }
    let renewed = scene.issue(41).await?;
    expect_grants(
        &admit(
            host,
            scene.router.feed(&router_sync)?,
            &scene.router_binding,
            &renewed.token,
        )
        .await?,
        &[&first, &second],
        &[],
        "the demoted Operator's renewed ticket",
    )
}
