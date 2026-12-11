//! `approvals/DEL-15` V13 (R48) at Central's one-hour deadline, through the real path: a live
//! parent on Mac A passes on its delegate's request one second after the request's exact
//! one-hour deadline, before Central's grid alarm times it out. Central answers `tooLate`,
//! adds no destination, and ends the request as timed out.
//!
//! The one clock is driven across the hour as the Routers live through it: time moves to the
//! earliest wait still outstanding, never past it, so each Mac renews its machine bearer on its
//! own schedule; after each of Mac A's renewals, observed on its wire, Central grants every Mac
//! a fresh bearer and the delegate's holder socket renews its own. Time moves only while
//! neither Mac's link has a lease acquisition in flight or anything it sent unanswered, so
//! real I/O under load can never be outrun by the manual clock. Each Mac keeps its one
//! physical connection, and Mac A its one run registration, throughout.
#![expect(
    clippy::unwrap_used,
    reason = "Joined E2E case fails immediately on a broken fixture precondition."
)]

use std::time::Duration;

use router_clock::RuntimeClock as _;
use serde_json::json;
use switchboard_machine_enrollment::SecretValue;
use switchboard_message_system::test_support::{DriverWait, LeaseAcquisitions};

use super::fixture::{TwoMacRemoteCreateStack, WireLog};
use super::parent_approval_probes::{destinations, fired_waits_taken};
use super::parent_approval_support::{
    ChildHolder, coordination, parent_proof, request_state, text,
};

const PARENT_OPERATION: &str = "019a0000-0000-7000-8000-00000000d1a1";
const PASS_ON_OPERATION: &str = "019a0000-0000-7000-8000-00000000d1a2";
/// Central's approval window (`approvals/R48`), the oracle's own literal.
const APPROVAL_WINDOW: Duration = Duration::from_secs(3_600);
/// Central's alarm grid.
const GRID_SECONDS: i64 = 300;
/// Runtime turns given to pending I/O before the drive moves time.
const IDLE_TURNS_BEFORE_TIME_MOVES: u32 = 256;

type Instant = chrono::DateTime<chrono::Utc>;

/// Whether one Mac's link is quiet in the one clock's sense. Its link driver itself reports
/// it idle: registered, with no heartbeat unanswered, no call, request or receipt awaiting
/// Central, no lease acquisition or renewal in flight, and no Mac call awaiting or holding its
/// answer; the driver knows a ping or a call the moment it writes it, where the tap records a
/// frame only once it has relayed it. On the wire as well, every heartbeat, renewal and call
/// either side sent has its answer (a call Central sent may still be on its way to the
/// driver), and every lease acquisition since the drive began has put its renewal there.
/// `dial_leases` counts the acquisitions that dialled rather than renewed. A closed socket or a
/// redial ends the case at once, saying which side closed it: a heartbeat or renewal left
/// unanswered by a closed socket is never answered, and the redial behind it waits on time
/// that would no longer move.
fn link_is_quiet(
    name: &str,
    driver: DriverWait,
    acquired: LeaseAcquisitions,
    log: &WireLog,
    dial_leases: usize,
) -> bool {
    assert_eq!(
        log.closed_connections(),
        0,
        "{name}'s link closed while time moved: {}",
        log.close_report()
    );
    assert_eq!(log.connections(), 1, "{name} redialled while time moved");
    driver == DriverWait::Idle
        && acquired.begun == acquired.finished
        && acquired.finished <= dial_leases + log.renewal_requests()
        && log.live_heartbeats_answered()
        && log.renewals_answered()
        && log.live_calls_answered()
}

/// Waits until both Macs' links are quiet, so moving time cannot outrun either. Both Routers
/// live on the one clock and each renews on its own schedule: a renewal's store write and
/// Central's commit are real disk I/O, which takes real time where a commit is flushed to
/// disk, so neither Mac's renewal may be left in flight when time moves.
async fn settle(stack: &TwoMacRemoteCreateStack, dial_leases: [usize; 2]) {
    for _ in 0..IDLE_TURNS_BEFORE_TIME_MOVES {
        tokio::task::yield_now().await;
    }
    let [mut leases_a, mut leases_b] =
        [&stack.mac_a, &stack.mac_b].map(|mac| mac.mac.lease_acquisitions.clone());
    let [mut wire_a, mut wire_b] = [&stack.mac_a, &stack.mac_b].map(|mac| mac.wire.subscribe());
    let [mut driver_a, mut driver_b] =
        [&stack.mac_a, &stack.mac_b].map(|mac| mac.mac.driver_waits.clone());
    loop {
        let quiet_a = link_is_quiet(
            "Mac A",
            *driver_a.borrow_and_update(),
            *leases_a.borrow_and_update(),
            &wire_a.borrow_and_update(),
            dial_leases[0],
        );
        let quiet_b = link_is_quiet(
            "Mac B",
            *driver_b.borrow_and_update(),
            *leases_b.borrow_and_update(),
            &wire_b.borrow_and_update(),
            dial_leases[1],
        );
        if quiet_a && quiet_b {
            return;
        }
        tokio::select! {
            changed = driver_a.changed() => changed.unwrap(),
            changed = driver_b.changed() => changed.unwrap(),
            changed = leases_a.changed() => changed.unwrap(),
            changed = leases_b.changed() => changed.unwrap(),
            changed = wire_a.changed() => changed.unwrap(),
            changed = wire_b.changed() => changed.unwrap(),
        }
    }
}

/// Hands both Macs a bearer Central grants now, and renews the holder socket's when there is
/// one, so the next renewal each Router makes on its own schedule presents a fresh grant.
async fn grant_fresh_bearers(
    stack: &TwoMacRemoteCreateStack,
    holder: Option<&mut ChildHolder>,
    enrollments: &[String; 2],
) {
    for (mac, enrollment) in [&stack.mac_a, &stack.mac_b].into_iter().zip(enrollments) {
        let bearer = stack
            .central
            .grant_machine_token(mac.machine_id.as_str(), enrollment)
            .await
            .unwrap();
        mac.mac.refresh.renew(SecretValue::new(bearer).unwrap());
    }
    if let Some(holder) = holder {
        holder.renew(stack).await;
    }
}

/// Lives through the one clock to `target` as the Routers would: time moves to the earliest
/// wait still outstanding (registered before the drive began or since), never past it and never
/// past `target`, once pending I/O is settled;
/// after each renewal Mac A makes on its own schedule, every bearer is granted afresh (the
/// delegate holder's too, when a case holds one). Answers how many renewals Mac A made.
pub(super) async fn live_until(
    stack: &TwoMacRemoteCreateStack,
    mut holder: Option<&mut ChildHolder>,
    target: Instant,
) -> usize {
    let enrollments = [&stack.mac_a, &stack.mac_b].map(|mac| {
        let link = mac.mac.system.central_calls().registered_link().unwrap();
        link.enrollment().enrollment_id.as_str().to_owned()
    });
    let dial_leases = [&stack.mac_a, &stack.mac_b].map(|mac| {
        let acquired = *mac.mac.lease_acquisitions.borrow();
        assert_eq!(acquired.begun, acquired.finished, "a lease is in flight");
        acquired.finished - mac.wire.log().renewal_requests()
    });
    let mut renewed = 0;
    loop {
        // A Router whose heartbeat or renewal timer fired has woken and acted on it before its
        // link is judged quiet, so a heartbeat about to be sent is never counted as answered.
        fired_waits_taken(stack).await;
        settle(stack, dial_leases).await;
        let renewals = stack.mac_a.wire.log().renewals();
        if renewals > renewed {
            renewed = renewals;
            grant_fresh_bearers(stack, holder.as_deref_mut(), &enrollments).await;
        }
        let left = (target - stack.clock.utc_now())
            .to_std()
            .unwrap_or_default();
        if left.is_zero() {
            return renewed;
        }
        let now = stack.clock.monotonic_now();
        // Every wait not yet dropped, however early it was registered: a loop already parked
        // when the drive began (its renewal wait included) is still waiting.
        let next = stack
            .clock
            .wait_registrations_since(0)
            .into_iter()
            .filter(|wait| !wait.dropped && wait.deadline > now)
            .map(|wait| wait.deadline.saturating_duration_since(now))
            .min()
            .map_or(left, |next| next.min(left));
        stack.clock.advance(next).unwrap();
    }
}

#[tokio::test]
async fn a_pass_on_one_second_past_the_deadline_is_too_late_and_adds_no_destination() {
    // Arrange: a live parent on Mac A and one request of its delegate, raised now.
    let stack = TwoMacRemoteCreateStack::start().await;
    let (parent, parent_central, bearer) = stack
        .mac_a
        .start_operator_session(
            PARENT_OPERATION,
            stack.workspace_a.clone(),
            stack.mac_a.root.path(),
        )
        .await;
    let proof = parent_proof(&stack, &parent).await;
    let mut holder = ChildHolder::open(&stack).await;
    let child = holder.delegate_of(&stack, &proof.central_session_id).await;
    let raised_at = stack.clock.utc_now();
    let request = holder.raise(&child, 1).await;
    let routed = vec![vec![text("parent_session"), text(parent_central.as_str())]];
    assert_eq!(destinations(&stack, &request).await, routed);
    let past_deadline = raised_at + APPROVAL_WINDOW + Duration::from_secs(1);
    let deadline_seconds = (raised_at + APPROVAL_WINDOW).timestamp();
    let alarm_mark = deadline_seconds + (-deadline_seconds).rem_euclid(GRID_SECONDS);
    assert!(
        past_deadline.timestamp() < alarm_mark,
        "the case needs time between the deadline and Central's alarm mark"
    );

    // Act: live through the hour to one second past the deadline.
    let renewals = live_until(&stack, Some(&mut holder), past_deadline).await;

    // Assert: the request still waits, and Mac A renewed its bearer on its one live link
    // throughout: it never redialled or registered its run again.
    assert_eq!(stack.clock.utc_now(), past_deadline);
    assert_eq!(request_state(&stack, &request).await[0][0], text("waiting"));
    let wire = stack.mac_a.wire.log();
    assert!(
        renewals >= 6,
        "an hour of 600-second bearers: {renewals} renewals"
    );
    assert_eq!(wire.connections(), 1);
    assert_eq!(wire.registrations(), 1);

    // Act: the parent passes it on.
    let passed = coordination(
        &stack,
        Some(&bearer),
        "approval_pass_on",
        json!({"requestId": request, "operationId": PASS_ON_OPERATION}),
    )
    .await;

    // Assert (R48): too late, no destination added, and the request ended as timed out.
    assert_eq!(*passed.returned(), json!({"kind": "tooLate"}));
    assert_eq!(destinations(&stack, &request).await, routed);
    assert_eq!(request_state(&stack, &request).await[0][0], text("ended"));
    let replayed = coordination(
        &stack,
        Some(&bearer),
        "approval_pass_on",
        json!({"requestId": request, "operationId": PASS_ON_OPERATION}),
    )
    .await;
    assert_eq!(*replayed.returned(), json!({"kind": "tooLate"}));
    assert_eq!(destinations(&stack, &request).await, routed);

    drop(holder);
    stack.close().await;
}
