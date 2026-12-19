//! A live signing-key rotation and an emergency revocation reaching open feeds
//! (`sessions/DEL-23`, PQ contract §3 grace-key rotation and §5 emergency revoke).
//!
//! With the Router's and the daemon's sessions open, a second key is staged and activated, which
//! puts the first key in grace: a ticket signed by the first key still admits, and one signed by
//! the second admits. Retiring the first key once every ticket it signed has expired removes it:
//! its ticket is refused while the second key's still admits. The admission clock stays at the
//! scenario's time throughout, so each refusal comes from the key, never from a ticket's
//! expiry. Finally the second key is revoked during the same follow, and the revocation's own
//! wake delivers it: no later change is needed to cut the second key's ticket.

use super::feed_expectations::{expect_grants, expect_key_revoked};
use super::live_scene::LiveScene;
use super::{TicketAuthorityHost, admit};
use crate::ConformanceResult as Result;
use crate::signin_fixtures::NOW_SECONDS;
use central_link_protocol::ticket_authority_feed::AuthorityDelta;
use fleet_signin::ticket_authority::TicketAdmissionRefusal;
use workspace_capability_ticket::{CLOCK_SKEW_MS, MAX_TICKET_TTL_MS};
use workspace_ids::TicketAuthoritySyncId;
use workspace_model::workspace_membership::WorkspaceRole;

/// The one key event `delta` must be.
pub(super) fn expect_key_event(
    delta: &AuthorityDelta,
    expected: &str,
    kid: &str,
    label: &str,
) -> Result<()> {
    let actual = match delta {
        AuthorityDelta::TicketKeyStaged { kid, .. } => ("staged", kid),
        AuthorityDelta::TicketKeyActivated { kid } => ("activated", kid),
        AuthorityDelta::TicketKeyGraced { kid } => ("graced", kid),
        AuthorityDelta::TicketKeyRetired { kid } => ("retired", kid),
        AuthorityDelta::TicketKeyRevoked { kid } => ("revoked", kid),
        AuthorityDelta::Floor { .. } => {
            return Err(format!("{label}: received {delta:?}, expected the key {expected}").into());
        }
    };
    if actual.0 != expected || actual.1.as_str() != kid {
        return Err(format!("{label}: received {delta:?}, expected {kid} {expected}").into());
    }
    Ok(())
}

/// Both subscribers' next pushes are exactly `events`, in order.
async fn expect_key_events(
    scene: &mut LiveScene,
    syncs: &(TicketAuthoritySyncId, TicketAuthoritySyncId),
    events: &[(&str, &str)],
) -> Result<()> {
    for (expected, kid) in events {
        let pushed = scene.router.next_push(&syncs.0).await?;
        expect_key_event(&pushed, expected, kid, "the Router")?;
        let pushed = scene.daemon.next_push(&syncs.1).await?;
        expect_key_event(&pushed, expected, kid, "the daemon")?;
    }
    Ok(())
}

/// The ticket's admission on both feeds: `Ok` with both workspaces, or the refusal both give.
async fn admit_on_both(
    host: &impl TicketAuthorityHost,
    scene: &LiveScene,
    syncs: &(TicketAuthoritySyncId, TicketAuthoritySyncId),
    token: &str,
    label: &str,
) -> Result<std::result::Result<(), TicketAdmissionRefusal>> {
    let workspaces = (scene.first_id()?, scene.second_id()?);
    let mut outcomes = Vec::new();
    for (feed, binding) in [
        (scene.router.feed(&syncs.0)?, &scene.router_binding),
        (scene.daemon.feed(&syncs.1)?, &scene.daemon_binding),
    ] {
        outcomes.push(match admit(host, feed, binding, token).await {
            Ok(admitted) => {
                expect_grants(&admitted, &[&workspaces.0, &workspaces.1], &[], label)?;
                Ok(())
            }
            Err(refusal) => Err(refusal),
        });
    }
    match outcomes.as_slice() {
        [router, daemon] if router == daemon => Ok(router.clone()),
        _ => Err(format!("{label}: the Router and the daemon disagree: {outcomes:?}").into()),
    }
}

pub async fn check_ticket_key_rotation_and_emergency_revocation_reach_open_feeds(
    host: &impl TicketAuthorityHost,
) -> Result<()> {
    let mut scene = LiveScene::open(host, WorkspaceRole::WorkspaceOperator).await?;
    let first_kid = scene.kid.clone();
    let first_ticket = scene.issue(10).await?;
    let syncs = scene.subscribe_both().await?;
    admit_on_both(host, &scene, &syncs, &first_ticket.token, "before rotation")
        .await?
        .map_err(|refusal| format!("the first key's ticket was refused: {refusal:?}"))?;

    // Stage: the second key is published and signs nothing yet.
    let second_kid = host.stage_ticket_signing_key().await?;
    host.wake_ticket_feeds().await?;
    expect_key_events(&mut scene, &syncs, &[("staged", &second_kid)]).await?;

    // Activate: the first key goes to grace, and both keys' tickets admit.
    host.activate_staged_ticket_signing_key(&second_kid).await?;
    host.wake_ticket_feeds().await?;
    expect_key_events(
        &mut scene,
        &syncs,
        &[("graced", &first_kid), ("activated", &second_kid)],
    )
    .await?;
    admit_on_both(host, &scene, &syncs, &first_ticket.token, "in grace")
        .await?
        .map_err(|refusal| format!("a graced key's ticket was refused: {refusal:?}"))?;
    let second_ticket = scene.issue(11).await?;
    if second_ticket.kid.as_str() != second_kid {
        return Err(format!(
            "the rotated key {second_kid} did not sign: {}",
            second_ticket.kid
        )
        .into());
    }
    admit_on_both(host, &scene, &syncs, &second_ticket.token, "rotated")
        .await?
        .map_err(|refusal| format!("the active key's ticket was refused: {refusal:?}"))?;

    // Retire the first key once every ticket it signed has expired, at Central's clock.
    let issued_until_ms = NOW_SECONDS * 1000 + i64::try_from(MAX_TICKET_TTL_MS)?;
    let retired_at_ms = issued_until_ms + i64::try_from(CLOCK_SKEW_MS)? + 1;
    host.retire_ticket_signing_key(&first_kid, retired_at_ms)
        .await?;
    host.wake_ticket_feeds().await?;
    expect_key_events(&mut scene, &syncs, &[("retired", &first_kid)]).await?;
    if !matches!(
        admit_on_both(host, &scene, &syncs, &first_ticket.token, "retired").await?,
        Err(TicketAdmissionRefusal::Ticket(_))
    ) {
        return Err("a retired key's ticket was admitted".into());
    }
    admit_on_both(
        host,
        &scene,
        &syncs,
        &second_ticket.token,
        "after retirement",
    )
    .await?
    .map_err(|refusal| format!("the active key's ticket was refused: {refusal:?}"))?;

    // Emergency revocation during the follow: its own wake cuts the active key's ticket.
    host.revoke_ticket_signing_key(&second_kid).await?;
    host.wake_ticket_feeds().await?;
    let pushed = scene.router.next_push(&syncs.0).await?;
    expect_key_revoked(pushed, &second_kid, "the Router")?;
    let pushed = scene.daemon.next_push(&syncs.1).await?;
    expect_key_revoked(pushed, &second_kid, "the daemon")?;
    if !matches!(
        admit_on_both(host, &scene, &syncs, &second_ticket.token, "revoked").await?,
        Err(TicketAdmissionRefusal::Ticket(_))
    ) {
        return Err("a revoked key's ticket was admitted".into());
    }
    Ok(())
}
