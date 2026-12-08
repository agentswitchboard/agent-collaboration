//! The owner's Switchboard link names exactly one approval, and a wait reads
//! the approval only within one absolute deadline on its injected clock:
//! however long each read or pause takes, no read starts after it, and a
//! still pending approval is refused there.
use std::time::Duration;

use codex_router_host::{SessionApprovalAction, SessionApprovalStanding};
use router_clock::RuntimeClock as _;

use super::{APPROVAL_WAIT_LIMIT, CHECK_REQUEST_DEADLINE, approval_link, wait_for_owner};
use crate::session_command_contract::SessionCommandError;
use crate::session_test_host::{APPROVAL, approval, manual_clock, with_clock_driven};

fn pending() -> codex_router_host::SessionApprovalSummary {
    approval(
        SessionApprovalAction::SessionAdmission,
        SessionApprovalStanding::Pending,
    )
}

#[test]
fn the_approval_link_opens_the_owners_switchboard_page_for_that_id() {
    assert_eq!(
        approval_link(APPROVAL),
        format!("https://auth.getagentswitchboard.com/approvals/{APPROVAL}")
    );
}

/// A read that returns `approved` only once the 16-minute cutoff has passed
/// (or exactly at it) is not acted on: the wait already ended still pending.
/// The same reply a second before the cutoff is accepted.
#[tokio::test]
async fn a_settled_reply_arriving_at_or_after_the_cutoff_is_not_accepted() {
    let one_second = Duration::from_secs(1);
    for (read_takes, accepted) in [
        (APPROVAL_WAIT_LIMIT + one_second, false),
        (APPROVAL_WAIT_LIMIT, false),
        (APPROVAL_WAIT_LIMIT - one_second, true),
    ] {
        let clock = manual_clock();
        let waited = wait_for_owner(&clock, APPROVAL, async |_budget| {
            clock.advance(read_takes).unwrap();
            Ok(approval(
                SessionApprovalAction::SessionAdmission,
                SessionApprovalStanding::Approved,
            ))
        })
        .await;
        if accepted {
            assert_eq!(
                waited.unwrap().standing,
                SessionApprovalStanding::Approved,
                "{read_takes:?}"
            );
        } else {
            assert!(
                matches!(waited, Err(SessionCommandError::StillPending(ref id)) if id == APPROVAL),
                "{read_takes:?}: {waited:?}"
            );
        }
    }
}

/// A read that never answers is cut off by the deadline on the injected
/// clock itself: it is still in flight just before 16 minutes, and the wait
/// ends still pending as soon as the clock reaches them.
#[tokio::test]
async fn a_read_that_never_answers_is_cut_off_at_the_deadline() {
    let clock = manual_clock();
    let waiting = wait_for_owner(&clock, APPROVAL, async |_budget| {
        std::future::pending::<Result<codex_router_host::SessionApprovalSummary, _>>().await
    });
    tokio::pin!(waiting);
    // Start the wait: it sets its deadline and its read is now in flight.
    assert!(futures_util::poll!(waiting.as_mut()).is_pending());
    // One second short of the deadline the read is still in flight.
    clock
        .advance(APPROVAL_WAIT_LIMIT - Duration::from_secs(1))
        .unwrap();
    assert!(
        futures_util::poll!(waiting.as_mut()).is_pending(),
        "the wait ended before its deadline"
    );
    // Reaching the deadline ends it at once, still pending.
    clock.advance(Duration::from_secs(1)).unwrap();
    let waited = waiting.await;
    assert!(matches!(waited, Err(SessionCommandError::StillPending(ref id)) if id == APPROVAL));
}

#[tokio::test]
async fn a_pending_wait_reads_until_its_absolute_deadline_and_no_longer() {
    let clock = manual_clock();
    let started = clock.monotonic_now();
    let deadline = started.after(APPROVAL_WAIT_LIMIT);
    let mut read_starts = Vec::new();
    let waited = with_clock_driven(
        &clock,
        wait_for_owner(&clock, APPROVAL, async |budget| {
            read_starts.push((clock.monotonic_now(), budget));
            Ok(pending())
        }),
    )
    .await;
    assert!(matches!(waited, Err(SessionCommandError::StillPending(id)) if id == APPROVAL));
    // It never stopped early, and no read started at or past the deadline.
    assert!(clock.monotonic_now() >= deadline);
    assert!(!read_starts.is_empty());
    for (at, budget) in &read_starts {
        assert!(*at < deadline, "a read started past the deadline");
        assert!(*budget <= CHECK_REQUEST_DEADLINE);
        assert!(*budget <= deadline.saturating_duration_since(*at));
    }
}

/// Reads that each take five minutes on the injected clock: the wait stops at
/// the 16-minute deadline after four reads, not after hundreds of polls, and
/// the last read is only given the time left.
#[tokio::test]
async fn slow_reads_end_the_wait_at_the_deadline_not_after_a_read_count() {
    const SLOW_READ: Duration = Duration::from_secs(5 * 60);
    let clock = manual_clock();
    let started = clock.monotonic_now();
    let deadline = started.after(APPROVAL_WAIT_LIMIT);
    let mut read_starts = Vec::new();
    let waited = with_clock_driven(
        &clock,
        wait_for_owner(&clock, APPROVAL, async |budget| {
            read_starts.push((clock.monotonic_now(), budget));
            clock.advance(SLOW_READ).unwrap();
            Ok(pending())
        }),
    )
    .await;
    assert!(matches!(waited, Err(SessionCommandError::StillPending(id)) if id == APPROVAL));
    assert_eq!(read_starts.len(), 4, "{read_starts:?}");
    for (at, budget) in &read_starts {
        assert!(*at < deadline, "a read started past the deadline");
        assert!(*budget <= deadline.saturating_duration_since(*at));
    }
    // The fourth read starts with under a minute left and is given no more.
    let (last_at, last_budget) = read_starts[3];
    assert!(deadline.saturating_duration_since(last_at) < Duration::from_secs(60));
    assert!(last_budget <= CHECK_REQUEST_DEADLINE);
}
