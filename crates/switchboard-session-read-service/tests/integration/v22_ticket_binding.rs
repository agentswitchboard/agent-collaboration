//! V22 (`sessions/DEL-23`, F2): a read under a ticket is bound to the ticket itself, not only to
//! its floors. With every floor unchanged, three changes each cut a held reply, a follow frame
//! held at release, and an idle follow with nothing to send: the key that signed the ticket is
//! removed, the injected clock reaches the ticket's expiry, or a different ticket authority feed
//! session becomes the ready one. A ticket that is current after the change reads on.

use std::sync::Arc;
use std::time::Duration;

use router_clock::RuntimeClock;
use switchboard_session_calls::{SessionCallResponse, SessionReadEnding};
use switchboard_session_ports::AdmittedTicketBinding;
use switchboard_session_ports::FollowFrames;
use switchboard_session_ports::test_support::{
    FIXTURE_TICKET_KID, fixture_feed_epoch, ticket_binding,
};
use workspace_ids::{TicketAuthoritySyncId, TicketSigningKeyId};

use crate::support::{
    Rig, bound_ticket_reader, finished, newest_page, next_within_turns, person, workspace,
};
use crate::v22_revocation::{live_follow, refused_end, spawn_next_frame};

/// Scheduler turns a cut follow may take to end; it never needs a new event.
const PROMPT_TURNS: usize = 2_000;
/// The ticket under test expires this long after the test starts: inside a call's deadline, so
/// the expiry, not the deadline, is what a held reply meets.
const TICKET_LIFE_MS: u64 = 5_000;
const OTHER_KID: &str = "01a22cde-9655-7901-9dfd-3bd58f3b9001";
const NEXT_FEED_EPOCH: &str = "01a22cde-9655-7901-9dfd-3bd58f3b9002";

fn fixture_kid() -> TicketSigningKeyId {
    FIXTURE_TICKET_KID.parse().expect("kid")
}

fn next_epoch() -> TicketAuthoritySyncId {
    NEXT_FEED_EPOCH.parse().expect("epoch")
}

/// One change that unbinds a ticket while leaving every floor where it was.
#[derive(Clone, Copy, Debug)]
enum Unbinding {
    /// Central retired or emergency-revoked the key that signed the ticket.
    KeyRemoved,
    /// The injected clock reached the ticket's expiry.
    Expired,
    /// The feed resynced in a new session carrying equal floors.
    FeedReplaced,
}

impl Unbinding {
    fn apply(self, rig: &Rig) {
        match self {
            Self::KeyRemoved => rig.gate.ticket_key_removed(&fixture_kid()),
            Self::Expired => rig
                .clock
                .advance(Duration::from_millis(TICKET_LIFE_MS))
                .expect("advance"),
            Self::FeedReplaced => rig.gate.authority_ready(next_epoch()),
        }
    }

    /// The same person's ticket as it would be admitted after the change: signed by a key
    /// still published, unexpired, in the ready feed session.
    fn current_after(self, start_ms: u64) -> AdmittedTicketBinding {
        let later = start_ms + 3_600_000;
        match self {
            Self::KeyRemoved => {
                ticket_binding(OTHER_KID.parse().expect("kid"), later, fixture_feed_epoch())
            }
            Self::Expired => ticket_binding(fixture_kid(), later, fixture_feed_epoch()),
            Self::FeedReplaced => ticket_binding(fixture_kid(), later, next_epoch()),
        }
    }
}

fn is_refused<Body>(response: &SessionCallResponse<Body>) -> bool {
    matches!(
        response,
        SessionCallResponse::Ending {
            ending: SessionReadEnding::Refused
        }
    )
}

async fn ticket_binding_matrix(change: Unbinding) {
    let rig = Rig::open().await;
    let a = workspace(1);
    let start_ms = u64::try_from(rig.clock.utc_now().timestamp_millis()).expect("after 1970");
    let old = bound_ticket_reader(
        person(2),
        &[&a],
        ticket_binding(
            fixture_kid(),
            start_ms + TICKET_LIFE_MS,
            fixture_feed_epoch(),
        ),
    );
    let quiet = rig.add_session("quiet-a", Some(&a), true).await;
    let busy = rig.add_session("busy-a", Some(&a), true).await;
    rig.save(&quiet, finished("q1", 1, "nothing after this"))
        .await;
    rig.save(&busy, finished("b1", 1, "first")).await;
    let connection = Arc::new(rig.connect());
    // Nothing is saved to the quiet session after this follow joins: it is idle when the
    // change lands, so only the change itself can end it.
    let mut idle = live_follow(&connection, &old, &quiet).await;
    let queued = live_follow(&connection, &old, &busy).await;
    let queued_event = rig.save(&busy, finished("b2", 2, "queued")).await;
    assert_eq!(
        next_within_turns(&mut idle, PROMPT_TURNS).await,
        None,
        "{change:?}: the idle follow has nothing to send before the change"
    );

    // A page and the queued follow frame are both prepared and wait at the release barrier.
    let held = rig.gate.release_hold().hold().await;
    let page = {
        let (connection, reader, session) = (Arc::clone(&connection), old.clone(), busy.clone());
        tokio::spawn(async move { newest_page(&connection, &reader, &session, 5).await })
    };
    let queued_next = spawn_next_frame(queued);
    rig.gate.release_hold().until_waiting(2).await;
    change.apply(&rig);
    drop(held);

    let page = page.await.expect("task");
    assert!(
        is_refused(&page),
        "{change:?}: the held page is refused: {page:?}"
    );
    let (frame, mut queued) = queued_next.await.expect("task");
    assert!(
        refused_end(frame.as_ref()),
        "{change:?}: queued event {queued_event}, held at release, is not sent: {frame:?}"
    );
    assert_eq!(queued.next_frame().await, None, "{change:?}: nothing after");
    let idle_end = next_within_turns(&mut idle, PROMPT_TURNS).await;
    assert!(
        refused_end(idle_end.as_ref()),
        "{change:?}: the idle follow ends at once, with no new event: {idle_end:?}"
    );
    assert_eq!(idle.next_frame().await, None, "{change:?}: nothing after");
    assert!(
        is_refused(&newest_page(&connection, &old, &busy, 5).await),
        "{change:?}: a new request under the unbound ticket is refused"
    );

    let current = bound_ticket_reader(person(2), &[&a], change.current_after(start_ms));
    assert!(
        matches!(
            newest_page(&connection, &current, &busy, 5).await,
            SessionCallResponse::Ok { .. }
        ),
        "{change:?}: a ticket current after the change reads on"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_removed_signing_key_cuts_held_replies_and_idle_follows() {
    ticket_binding_matrix(Unbinding::KeyRemoved).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn expiry_on_the_injected_clock_cuts_held_replies_and_idle_follows() {
    ticket_binding_matrix(Unbinding::Expired).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_replaced_feed_session_cuts_held_replies_and_idle_follows_at_equal_floors() {
    ticket_binding_matrix(Unbinding::FeedReplaced).await;
}
