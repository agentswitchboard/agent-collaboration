//! A message whose text reached its own session is Seen, also when no notice told the
//! session about it, so its sender is not told otherwise.
#![expect(
    clippy::unwrap_used,
    reason = "Fail at the unexpected stored handover state."
)]

use std::{future::Future, path::Path, sync::Arc, task::Context};

use router_clock::{ManualClock, RuntimeClock};
use switchboard_machine_core_store::{
    DirectHandoff, DirectHandoffChange, HandoffCommit, HandoffReceiptState, InboxDecision,
    InboxOfferExpiry, InboxStore, NoticeRefusalReason, WakeHandoff,
};
use switchboard_message_custody::{
    handover_notice::NoticeDeferred,
    inbox_read::{AdmittedLocalSession, InboxRead},
};
use workspace_model::Timestamp;

use super::{
    board_notice_fixtures::{
        MINUTE, RunningCustody, ScriptedNoticePort, ScriptedSession, TO_FIRST_MARK,
        before_first_mark, custody_over, direct_offer, keep, session, start, stop, written,
    },
    direct_message_v4_cases::{handoff, open_inbox, single_notice, until_seen},
    wake_arrival::wake_record,
};

const MESSAGE: &str = "019f0000-0000-7000-8000-000000000201";
const CANARY: &str = "019f0000-0000-7000-8000-000000000202";

fn caller(name: &str) -> AdmittedLocalSession {
    AdmittedLocalSession::admitted_by_local_session_directory(session(name))
}

async fn read_ids(running: &RunningCustody, name: &str, read: InboxRead) -> Vec<String> {
    let page = running
        .calls()
        .read_inbox_selection(caller(name), read)
        .await
        .unwrap();
    page.messages()
        .iter()
        .map(|message| message.message_id.to_string())
        .collect()
}

/// Custody answers its callers one at a time, so once this answer is here, everything an
/// earlier read set off is stored.
async fn after_earlier_reads(running: &RunningCustody) {
    let empty = read_ids(running, "charlie", InboxRead::Recent { limit: 20 }).await;
    assert!(empty.is_empty(), "{empty:?}");
}

async fn store_state(
    store: &mut InboxStore,
    expected: DirectHandoff,
    next: DirectHandoff,
    now: Timestamp,
) {
    if expected == next {
        return;
    }
    let change = DirectHandoffChange {
        message_id: MESSAGE.parse().unwrap(),
        expected,
        next,
    };
    assert_eq!(
        store
            .compare_and_set_direct_handoffs(&session("alpha"), &[change], now)
            .await
            .unwrap(),
        HandoffCommit::Committed
    );
}

async fn custody_that_offers_nothing(database: &Path, clock: &Arc<ManualClock>) -> RunningCustody {
    start(custody_over(database, clock, ScriptedNoticePort::new([])).await)
}

/// Every handover state a message can be in when its session reads it, with what reading
/// makes of it. The answers come from the owner's words "inbox to session sent is seen"
/// and his order of 25 December 2026.
#[tokio::test]
async fn reading_makes_every_unsettled_message_seen_and_leaves_the_others_alone() {
    let seen_before = Timestamp::from_timestamp_millis(1).unwrap();
    let recorded = DirectHandoff::Seen {
        completed_at: seen_before,
        receipt: HandoffReceiptState::Recorded,
    };
    let still_owed = DirectHandoff::Seen {
        completed_at: seen_before,
        receipt: HandoffReceiptState::Owed,
    };
    let refused = DirectHandoff::NoticeRefused {
        reason: NoticeRefusalReason::CannotSteer,
        receipt: HandoffReceiptState::Recorded,
    };
    let mut read_as_seen = 0;
    let mut left_alone = 0;
    for exact in [false, true] {
        for (before, shown, becomes_seen) in [
            (DirectHandoff::Waiting, true, true),
            (DirectHandoff::NotKnown, true, true),
            (DirectHandoff::NotSeen { reason: None }, true, true),
            (
                DirectHandoff::NotSeen {
                    reason: Some(switchboard_machine_core_store::NotSeenReason::SessionClosed),
                },
                true,
                true,
            ),
            (recorded, true, false),
            (still_owed, true, false),
            (refused, false, false),
        ] {
            let root = tempfile::tempdir().unwrap();
            let database = root.path().join("machine_local.sqlite");
            let clock = before_first_mark();
            keep(&database, &clock, vec![direct_offer(MESSAGE, "alpha")]).await;
            let now = clock.utc_now();
            let mut store = open_inbox(&database).await;
            store_state(&mut store, DirectHandoff::Waiting, before, now).await;
            let running = custody_that_offers_nothing(&database, &clock).await;

            let read = if exact {
                InboxRead::Exact {
                    message_id: MESSAGE.parse().unwrap(),
                }
            } else {
                InboxRead::Recent { limit: 20 }
            };
            let ids = read_ids(&running, "alpha", read).await;
            after_earlier_reads(&running).await;

            assert_eq!(ids.len(), usize::from(shown), "{before:?}");
            let after = handoff(&mut store, MESSAGE).await;
            if becomes_seen {
                assert_eq!(
                    after,
                    DirectHandoff::Seen {
                        completed_at: now,
                        receipt: HandoffReceiptState::Owed,
                    },
                    "{before:?}"
                );
                read_as_seen += 1;
            } else {
                assert_eq!(after, before);
                left_alone += 1;
            }
            assert_eq!(
                store.has_handoff_receipt_owed().await.unwrap(),
                becomes_seen || before == still_owed
            );
            let failures = stop(running).await;
            assert!(failures.is_empty(), "{failures:?}");
        }
    }
    assert_eq!((read_as_seen, left_alone), (8, 6));
}

/// The inbox shows wakes too. A wake owes its session a turn, and reading its text must not
/// take that turn away.
#[tokio::test]
async fn a_page_settles_its_direct_message_and_leaves_its_wake_waiting() {
    let root = tempfile::tempdir().unwrap();
    let database = root.path().join("machine_local.sqlite");
    let clock = before_first_mark();
    let wake = wake_record(&clock);
    let own = wake.target.session_id.to_string();
    keep(&database, &clock, vec![direct_offer(MESSAGE, &own)]).await;
    let mut store = open_inbox(&database).await;
    store
        .record_delivery(
            &wake,
            InboxDecision::Accepted,
            clock.utc_now().timestamp_millis(),
            InboxOfferExpiry::SystemWithoutExpiry,
        )
        .await
        .unwrap();
    let running = custody_that_offers_nothing(&database, &clock).await;

    let mut ids = read_ids(&running, &own, InboxRead::Recent { limit: 20 }).await;
    let read = InboxRead::Exact {
        message_id: wake.message_id.clone(),
    };
    let exact = read_ids(&running, &own, read).await;
    after_earlier_reads(&running).await;

    ids.sort_unstable();
    let mut both = [MESSAGE.to_owned(), wake.message_id.to_string()];
    both.sort_unstable();
    assert_eq!(ids, both);
    assert_eq!(exact, [wake.message_id.to_string()]);
    let wakes = store.scan_wake_handoffs().await.unwrap().healthy;
    let wakes: Vec<_> = wakes.iter().map(|row| row.handoff).collect();
    assert_eq!(wakes, [WakeHandoff::Waiting]);
    assert!(matches!(
        handoff(&mut store, MESSAGE).await,
        DirectHandoff::Seen { .. }
    ));
    let failures = stop(running).await;
    assert!(failures.is_empty(), "{failures:?}");
}

/// A notice may be on its way while the session reads. Its own answer decides; reading does
/// not replace the evidence of the outstanding attempt.
#[tokio::test]
async fn reading_while_the_notice_is_being_written_leaves_that_attempt_open() {
    let root = tempfile::tempdir().unwrap();
    let database = root.path().join("machine_local.sqlite");
    let clock = before_first_mark();
    keep(&database, &clock, vec![direct_offer(MESSAGE, "alpha")]).await;
    let port = ScriptedNoticePort::new([("alpha", vec![ScriptedSession::NeverAnswers])]);
    let running = start(custody_over(&database, &clock, port.clone()).await);
    clock.advance(TO_FIRST_MARK).unwrap();
    assert_eq!(port.wait_for_offers(1).await, [single_notice("alpha")]);

    let ids = read_ids(&running, "alpha", InboxRead::Recent { limit: 20 }).await;
    after_earlier_reads(&running).await;

    assert_eq!(ids, [MESSAGE]);
    let mut store = open_inbox(&database).await;
    assert!(matches!(
        handoff(&mut store, MESSAGE).await,
        DirectHandoff::Writing { .. }
    ));
    let failures = stop(running).await;
    assert!(failures.is_empty(), "{failures:?}");
}

/// The session already has the text, so telling it "you have 1 new message" would only cost
/// a turn.
#[tokio::test]
async fn a_message_read_before_its_notice_is_not_announced_any_more() {
    let root = tempfile::tempdir().unwrap();
    let database = root.path().join("machine_local.sqlite");
    let clock = before_first_mark();
    keep(
        &database,
        &clock,
        vec![
            direct_offer(MESSAGE, "alpha"),
            direct_offer(CANARY, "bravo"),
        ],
    )
    .await;
    let port = ScriptedNoticePort::new([
        ("alpha", vec![written(&clock)]),
        ("bravo", vec![written(&clock)]),
    ]);
    let running = start(custody_over(&database, &clock, port.clone()).await);

    let ids = read_ids(&running, "alpha", InboxRead::Recent { limit: 20 }).await;
    after_earlier_reads(&running).await;
    clock.advance(TO_FIRST_MARK).unwrap();

    let mut store = open_inbox(&database).await;
    until_seen(&mut store, CANARY).await;
    assert_eq!(ids, [MESSAGE]);
    assert_eq!(port.offered(), [single_notice("bravo")]);
    let failures = stop(running).await;
    assert!(failures.is_empty(), "{failures:?}");
}

/// A message counts as read by the session it is for. Another session's read shows nothing
/// and changes nothing.
#[tokio::test]
async fn another_sessions_read_leaves_the_message_waiting() {
    let root = tempfile::tempdir().unwrap();
    let database = root.path().join("machine_local.sqlite");
    let clock = before_first_mark();
    keep(&database, &clock, vec![direct_offer(MESSAGE, "alpha")]).await;
    let running = custody_that_offers_nothing(&database, &clock).await;

    for read in [
        InboxRead::Recent { limit: 20 },
        InboxRead::Exact {
            message_id: MESSAGE.parse().unwrap(),
        },
    ] {
        assert!(read_ids(&running, "bravo", read).await.is_empty());
    }
    after_earlier_reads(&running).await;

    let mut store = open_inbox(&database).await;
    assert_eq!(handoff(&mut store, MESSAGE).await, DirectHandoff::Waiting);
    let failures = stop(running).await;
    assert!(failures.is_empty(), "{failures:?}");
}

/// Nobody received the text when the caller went away before the answer, so nobody read it.
#[tokio::test]
async fn a_read_whose_caller_is_gone_does_not_count() {
    let root = tempfile::tempdir().unwrap();
    let database = root.path().join("machine_local.sqlite");
    let clock = before_first_mark();
    keep(&database, &clock, vec![direct_offer(MESSAGE, "alpha")]).await;
    let running = custody_that_offers_nothing(&database, &clock).await;

    let admission = running.calls().reserve().await.unwrap();
    let pending = admission.read_inbox(caller("alpha"), 20);
    let mut answer = Box::pin(pending.resolve());
    let mut waiting = Context::from_waker(std::task::Waker::noop());
    assert!(answer.as_mut().poll(&mut waiting).is_pending());
    drop(answer);
    after_earlier_reads(&running).await;

    let mut store = open_inbox(&database).await;
    assert_eq!(handoff(&mut store, MESSAGE).await, DirectHandoff::Waiting);
    let failures = stop(running).await;
    assert!(failures.is_empty(), "{failures:?}");
}

/// A session that is away keeps its notice waiting; reading one message settles that one and
/// the next notice still covers the other.
#[tokio::test]
async fn the_notice_still_covers_the_messages_the_session_did_not_read() {
    let root = tempfile::tempdir().unwrap();
    let database = root.path().join("machine_local.sqlite");
    let clock = before_first_mark();
    keep(
        &database,
        &clock,
        vec![
            direct_offer(MESSAGE, "alpha"),
            direct_offer(CANARY, "alpha"),
        ],
    )
    .await;
    let port = ScriptedNoticePort::new([(
        "alpha",
        vec![
            ScriptedSession::NotReady(NoticeDeferred::WaitingForSession),
            written(&clock),
        ],
    )]);
    let running = start(custody_over(&database, &clock, port.clone()).await);
    clock.advance(TO_FIRST_MARK).unwrap();
    port.wait_for_ready_calls(1).await;

    let read = InboxRead::Exact {
        message_id: MESSAGE.parse().unwrap(),
    };
    assert_eq!(read_ids(&running, "alpha", read).await, [MESSAGE]);
    after_earlier_reads(&running).await;
    clock.advance(MINUTE).unwrap();

    let mut store = open_inbox(&database).await;
    until_seen(&mut store, CANARY).await;
    assert_eq!(port.offered(), [single_notice("alpha")]);
    assert_eq!(port.claim_counts(), [1]);
    let failures = stop(running).await;
    assert!(failures.is_empty(), "{failures:?}");
}
