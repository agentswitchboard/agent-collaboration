//! V22 (`sessions/DEL-23`, PQ contract §5): a `TicketKeyStaged` committed inside the snapshot
//! cut, with its stage notification delayed, on the real Router and daemon receivers side by
//! side against this Central.
//!
//! Both receivers start ready on the first key. With every post-commit wake held, a second key
//! is staged and activated and signs the Member's ticket: neither receiver has its stage row,
//! so both refuse that ticket as `UnknownKeyId` while the first key reads. Both receivers then
//! reconnect, and each new session is held after its snapshot; with both cuts open, a third key
//! is staged and activated, its wakes still held. Each catch-up carries those rows before
//! `Ready`, so a ticket under the third key is admitted, and reads, on the first try on both,
//! while the wakes are still held. Releasing the delayed notifications afterwards changes
//! nothing: both stay ready on the same session and keep reading under every published key.

use super::super::person_link_edges::{NativeEdgeHost, NativeHold};
use super::super::router_ticket_reads::{RouterLink, RouterReads};
use super::super::support::Result;
use super::{DaemonReads, ROUNDS, Receiver, ready_after};
use central_link_protocol::ticket_authority_feed::{AuthorityDelta, TicketAuthorityFeedFrame};
use collaboration_central_conformance::signin_fixtures::person_link::{
    HeldCentralTurn, RouterTicketScene, TicketAuthorityHost,
};
use fleet_signin::ticket_authority::{FeedBinding, TicketAdmissionRefusal};
use router_clock::ManualClock;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use switchboard_central_link::ticket_authority_lane::TicketAuthoritySink;
use switchboard_session_read_service::test_support::PROMPT_TURNS;
use switchboard_ticket_authority::TicketAuthorityGate;
use workspace_capability_ticket::TicketVerificationError;
use workspace_ids::{TicketAuthoritySyncId, TicketSigningKeyId};

/// The real gate behind a pass-through that remembers the key events its current session
/// pushed, so the test can count what a delayed notification delivers.
struct RecordedGate {
    gate: Arc<TicketAuthorityGate>,
    key_events: Mutex<Vec<AuthorityDelta>>,
}

impl RecordedGate {
    fn new(gate: &Arc<TicketAuthorityGate>) -> Arc<Self> {
        Arc::new(Self {
            gate: Arc::clone(gate),
            key_events: Mutex::new(Vec::new()),
        })
    }

    /// How many key events this session pushed for `kid`, as (stages, activations).
    fn pushed_for(&self, kid: &TicketSigningKeyId) -> (usize, usize) {
        let events = self
            .key_events
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let staged = events
            .iter()
            .filter(|event| matches!(event, AuthorityDelta::TicketKeyStaged { kid: staged, .. } if staged == kid))
            .count();
        let activated = events
            .iter()
            .filter(|event| matches!(event, AuthorityDelta::TicketKeyActivated { kid: active } if active == kid))
            .count();
        (staged, activated)
    }
}

impl TicketAuthoritySink for RecordedGate {
    fn begin(&self, sync_id: TicketAuthoritySyncId) {
        self.key_events
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        self.gate.begin(sync_id);
    }

    fn link_lost(&self) {
        self.gate.link_lost();
    }

    fn receive(&self, frame: TicketAuthorityFeedFrame) -> bool {
        if let TicketAuthorityFeedFrame::Push(push) = &frame
            && !matches!(push.delta, AuthorityDelta::Floor { .. })
        {
            self.key_events
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(push.delta.clone());
        }
        self.gate.receive(frame)
    }
}

/// Each receiver's session was pushed `kid`'s stage and activation exactly once.
fn expect_applied_once(recorded: &[(&str, &RecordedGate)], kid: &str, when: &str) -> Result<()> {
    let kid: TicketSigningKeyId = kid.parse()?;
    for (label, gate) in recorded {
        let (staged, activated) = gate.pushed_for(&kid);
        if (staged, activated) != (1, 1) {
            return Err(format!(
                "{label} was pushed {kid}'s stage {staged} and activation {activated} times {when}, \
                 expected once each"
            )
            .into());
        }
    }
    Ok(())
}

/// Every scheduler turn a live push is given to reach both receivers.
async fn settle() {
    for _ in 0..ROUNDS * PROMPT_TURNS {
        tokio::task::yield_now().await;
    }
}

/// Waits until a new session reaches `held`, stepping the Router's clock as a running Router's
/// does so its dial is never stuck behind a backoff.
async fn until_held_stepping(held: &mut NativeHold, clock: &ManualClock) -> Result<()> {
    let mut arrived = std::pin::pin!(held.until_held());
    for _ in 0..ROUNDS {
        tokio::select! {
            biased;
            reached = &mut arrived => return reached,
            () = async {
                for _ in 0..PROMPT_TURNS {
                    tokio::task::yield_now().await;
                }
            } => {}
        }
        clock.advance(Duration::from_millis(250))?;
    }
    Err("the Router's new session never reached its snapshot hold".into())
}

async fn staged_key_inside_the_snapshot_cut(
    host: &NativeEdgeHost,
    scene: RouterTicketScene,
) -> Result<()> {
    let router = RouterReads::open(&scene).await?;
    let router_feed = RecordedGate::new(&router.gate);
    let mut link =
        RouterLink::start_with_sink(&scene, Arc::clone(&router_feed) as _, &router.clock);
    let first_router_epoch = link.ready_after(&router.gate, None, &router.clock).await?;
    let daemon = DaemonReads::open(&scene).await?;
    let daemon_feed = RecordedGate::new(&daemon.gate);
    let client = daemon.signin.client();
    let mut subscription = client
        .subscribe_ticket_authority(scene.machine_id.clone(), Arc::clone(&daemon_feed) as _)
        .await?;
    let first_daemon_epoch = ready_after(&daemon.gate, &mut subscription, None).await?;
    let receivers = [
        Receiver {
            label: "the Router",
            gate: &router.gate,
            binding: FeedBinding::router(&scene.organization, &scene.machine_id)?,
            reader: &router.reader,
        },
        Receiver {
            label: "the daemon",
            gate: &daemon.gate,
            binding: FeedBinding::daemon(&scene.organization, &scene.member, &scene.machine_id)?,
            reader: &daemon.reader,
        },
    ];
    for receiver in &receivers {
        receiver
            .reads_under(&scene.ticket, "the first key's ticket")
            .await?;
    }

    // Before a stage row applies: every wake held, the second key staged and activated.
    host.hold_ticket_feed_wakes().await?;
    let second_kid = host.stage_ticket_signing_key().await?;
    host.wake_ticket_feeds().await?;
    host.activate_staged_ticket_signing_key(&second_kid).await?;
    host.wake_ticket_feeds().await?;
    let second = scene.issue_member_ticket(host, 22).await?;
    if second.kid.as_str() != second_kid {
        return Err(format!("the ticket was signed by {}, not {second_kid}", second.kid).into());
    }
    settle().await;
    for receiver in &receivers {
        let refused = receiver.admit(&second.token).await;
        if refused.as_ref().err()
            != Some(&TicketAdmissionRefusal::Ticket(
                TicketVerificationError::UnknownKeyId,
            ))
        {
            return Err(format!(
                "{}: an unapplied stage row was not refused as an unknown key: {:?}",
                receiver.label,
                refused.map(|admitted| admitted.principal)
            )
            .into());
        }
        receiver
            .reads_under(
                &scene.ticket,
                "the first key's ticket while the stage is held",
            )
            .await?;
    }

    // Both receivers reconnect; each new session is held between its snapshot and its catch-up.
    let mut router_hold = host.hold_ticket_feed_after_snapshot().await?;
    link.stop().await?;
    let mut link =
        RouterLink::start_with_sink(&scene, Arc::clone(&router_feed) as _, &router.clock);
    until_held_stepping(&mut router_hold, &router.clock).await?;
    let mut daemon_hold = host.hold_ticket_feed_after_snapshot().await?;
    drop(subscription);
    let mut subscription = client
        .subscribe_ticket_authority(scene.machine_id.clone(), Arc::clone(&daemon_feed) as _)
        .await?;
    daemon_hold.until_held().await?;

    // Inside both cuts, wakes still held: the third key is staged, then activated.
    let third_kid = host.stage_ticket_signing_key().await?;
    host.wake_ticket_feeds().await?;
    host.activate_staged_ticket_signing_key(&third_kid).await?;
    host.wake_ticket_feeds().await?;
    router_hold.release().await?;
    daemon_hold.release().await?;
    let router_epoch = link
        .ready_after(&router.gate, Some(&first_router_epoch), &router.clock)
        .await?;
    let daemon_epoch =
        ready_after(&daemon.gate, &mut subscription, Some(&first_daemon_epoch)).await?;
    let recorded = [
        ("the Router", router_feed.as_ref()),
        ("the daemon", daemon_feed.as_ref()),
    ];
    expect_applied_once(&recorded, &third_kid, "by its catch-up")?;

    // Applied before Ready: admitted on the first try, with every wake still held.
    let third = scene.issue_member_ticket(host, 23).await?;
    if third.kid.as_str() != third_kid {
        return Err(format!("the ticket was signed by {}, not {third_kid}", third.kid).into());
    }
    for receiver in &receivers {
        receiver
            .reads_under(&third.token, "a ticket under the key staged inside the cut")
            .await?;
        receiver
            .reads_under(&second.token, "the second key's ticket after the snapshot")
            .await?;
    }

    // The delayed stage notifications arrive after Ready: nothing is applied twice.
    host.release_ticket_feed_wakes().await?;
    settle().await;
    if router.gate.ready_epoch().as_ref() != Some(&router_epoch)
        || daemon.gate.ready_epoch().as_ref() != Some(&daemon_epoch)
        || subscription.has_ended()
    {
        return Err("a delayed stage notification broke a ready session".into());
    }
    expect_applied_once(&recorded, &third_kid, "after the delayed notification")?;
    for receiver in &receivers {
        receiver
            .reads_under(
                &third.token,
                "the third key's ticket after the delayed notification",
            )
            .await?;
        receiver
            .reads_under(
                &second.token,
                "the second key's ticket after the delayed notification",
            )
            .await?;
    }

    drop(subscription);
    drop(client);
    daemon.signin.close().await;
    link.stop().await
}

#[tokio::test]
async fn native_router_and_daemon_apply_staged_key_inside_snapshot_cut_and_dedup_delayed_wake()
-> Result {
    super::super::person_link_edges::with_host(async |host| {
        let scene = collaboration_central_conformance::signin_fixtures::person_link::open_router_ticket_scene(host).await?;
        staged_key_inside_the_snapshot_cut(host, scene).await
    })
    .await
}
