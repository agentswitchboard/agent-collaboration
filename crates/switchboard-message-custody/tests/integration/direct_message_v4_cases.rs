//! DEL-04 V4. Durable direct notices across minute marks and reconnects.
#![expect(
    clippy::panic,
    clippy::unwrap_used,
    reason = "Fail at the unexpected notice, decision or stored inbox row."
)]

use std::{path::Path, sync::Arc, time::Duration};

use central_link_client::{LinkLaneDisposition, ValidatedDeliveryOffer};
use central_link_protocol::{DeliveryMessage, DirectOfferBody};
use router_clock::{ClockNow, ManualClock};
use runtime_primitives::Clock;
use switchboard_machine_core_store::{
    DirectHandoff, HandoffReceiptState, InboxDecision, InboxStore, MachineLocalStore,
};
use switchboard_message_custody::inbox_read::{AdmittedLocalSession, InboxRead};
use switchboard_message_custody::{
    flush_marks::next_mark_after, handover_notice::NoticeDeferred,
    receipt_delivery::ReceiptFrameOutcome, recipient_inbox::InboxOfferResult,
};
use workspace_model::central_mail::MessageBody;

use super::{
    batch_replay::new_admission,
    board_notice_fixtures::{
        MINUTE, OfferedNotice, ScriptedNoticePort, ScriptedSession, TO_FIRST_MARK,
        before_first_mark, custody_over, direct_offer, inbox, keep, session, start, stop, written,
    },
};

const BATCH: [(&str, &str); 5] = [
    ("019f0000-0000-7000-8000-000000000101", "msg-1"),
    ("019f0000-0000-7000-8000-000000000102", "msg-2"),
    ("019f0000-0000-7000-8000-000000000103", "msg-3"),
    ("019f0000-0000-7000-8000-000000000104", "msg-4"),
    ("019f0000-0000-7000-8000-000000000105", "msg-5"),
];
const CANARY: &str = "019f0000-0000-7000-8000-000000000106";
const WAITING: &str = "019f0000-0000-7000-8000-000000000107";
const DUPLICATE: &str = "019f0000-0000-7000-8000-000000000108";

fn batch_offer((id, text): (&str, &str)) -> ValidatedDeliveryOffer {
    let (mut message, time_left) = direct_offer(id, "alpha").into_parts();
    let DeliveryMessage::Direct(direct) = message.as_mut() else {
        panic!("expected a direct offer");
    };
    let DirectOfferBody::Direct { body, .. } = &mut direct.body;
    *body = text.to_owned().try_into().unwrap();
    ValidatedDeliveryOffer::new(message, time_left).unwrap()
}

pub(super) fn single_notice(target: &str) -> OfferedNotice {
    OfferedNotice {
        session: target.to_owned(),
        text: "You have 1 new message. Read them with message_inbox.".to_owned(),
        board_notices: vec![],
    }
}

pub(super) async fn open_inbox(database: &Path) -> InboxStore {
    InboxStore::new(MachineLocalStore::open(database).await.unwrap())
}

pub(super) async fn handoff(store: &mut InboxStore, id: &str) -> DirectHandoff {
    let scan = store.scan_direct_handoffs().await.unwrap();
    assert!(scan.corrupt_rows.is_empty(), "{:?}", scan.corrupt_rows);
    scan.healthy
        .iter()
        .find(|row| row.message_id.as_str() == id)
        .unwrap_or_else(|| panic!("missing direct message {id}"))
        .handoff
}

// The writer observes the offer before custody commits its outcome.
pub(super) async fn until_seen(store: &mut InboxStore, id: &str) {
    super::wait_for_stored_handoff(
        &format!("direct message {id} to reach Seen"),
        async || handoff(store, id).await,
        |state| matches!(state, DirectHandoff::Seen { .. }),
    )
    .await;
}

pub(super) async fn assert_alpha_inbox(store: &mut InboxStore, expected: &[(&str, &str)]) {
    let scan = store
        .direct_inbox_messages(&session("alpha"), 20)
        .await
        .unwrap();
    assert!(scan.corrupt_rows.is_empty(), "{:?}", scan.corrupt_rows);
    let mut contents: Vec<_> = scan
        .healthy
        .iter()
        .map(|message| {
            assert_eq!(message.target, session("alpha"));
            let MessageBody::Direct { body, .. } = &message.body else {
                panic!("expected a direct message");
            };
            (message.message_id.as_str(), body.as_str())
        })
        .collect();
    contents.sort_unstable();
    assert_eq!(contents, expected);
}

#[tokio::test]
async fn five_direct_messages_in_one_minute_produce_one_batched_handover_and_full_inbox_read() {
    let root = tempfile::tempdir().unwrap();
    let database = root.path().join("machine_local.sqlite");
    let clock = before_first_mark();
    keep(
        &database,
        &clock,
        BATCH.into_iter().map(batch_offer).collect(),
    )
    .await;
    let port = ScriptedNoticePort::new([
        ("alpha", vec![written(&clock)]),
        ("bravo", vec![written(&clock)]),
    ]);
    // Open the second sender before custody starts. Deliver its canary
    // only after observing the first batch, without reopening the live store.
    let mut canary_inbox = inbox(&database, &clock).await;
    let mut store = open_inbox(&database).await;
    let running = start(custody_over(&database, &clock, port.clone()).await);

    clock.advance(TO_FIRST_MARK).unwrap();
    let batch = OfferedNotice {
        session: "alpha".to_owned(),
        text: "You have 5 new messages. Read them with message_inbox.".to_owned(),
        board_notices: vec![],
    };
    assert_eq!(port.wait_for_offers(1).await, std::slice::from_ref(&batch));
    assert_eq!(port.claim_counts(), [5]);
    for (id, _) in BATCH {
        until_seen(&mut store, id).await;
    }
    assert_alpha_inbox(&mut store, &BATCH).await;

    assert_eq!(
        canary_inbox
            .receive_offer(direct_offer(CANARY, "bravo"), clock.utc_now())
            .await
            .unwrap(),
        InboxOfferResult::Recorded {
            decision: InboxDecision::Accepted
        }
    );
    drop(canary_inbox);
    clock.advance(MINUTE).unwrap();
    until_seen(&mut store, CANARY).await;
    let failures = stop(running).await;
    assert!(failures.is_empty(), "{failures:?}");
    assert_eq!(port.offered(), [batch, single_notice("bravo")]);
    assert_eq!(port.ready_order(), ["alpha", "bravo"]);
}

#[tokio::test]
async fn direct_message_waits_across_quiet_mark_when_session_not_running_then_hands_over() {
    let root = tempfile::tempdir().unwrap();
    let database = root.path().join("machine_local.sqlite");
    let clock = before_first_mark();
    keep(
        &database,
        &clock,
        vec![
            direct_offer(WAITING, "alpha"),
            direct_offer(CANARY, "bravo"),
        ],
    )
    .await;
    let port = ScriptedNoticePort::new([
        (
            "alpha",
            vec![
                ScriptedSession::NotReady(NoticeDeferred::WaitingForSession),
                written(&clock),
            ],
        ),
        ("bravo", vec![written(&clock)]),
    ]);
    let mut store = open_inbox(&database).await;
    let running = start(custody_over(&database, &clock, port.clone()).await);

    clock.advance(TO_FIRST_MARK).unwrap();
    port.wait_for_ready_calls(2).await;
    until_seen(&mut store, CANARY).await;
    assert_eq!(port.ready_order(), ["alpha", "bravo"]);
    assert_eq!(port.offered(), [single_notice("bravo")]);
    assert_eq!(handoff(&mut store, WAITING).await, DirectHandoff::Waiting);

    clock.advance(MINUTE).unwrap();
    until_seen(&mut store, WAITING).await;
    let failures = stop(running).await;
    assert!(failures.is_empty(), "{failures:?}");
    assert_eq!(port.ready_order(), ["alpha", "bravo", "alpha"]);
    assert_eq!(
        port.offered(),
        [single_notice("bravo"), single_notice("alpha")]
    );
}

async fn reconnect_and_offer(
    database: &Path,
    clock: &Arc<ManualClock>,
    expected: InboxOfferResult,
) {
    let connection = new_admission(session("alpha").machine_id, clock.clone()).connection;
    let mut recipient = inbox(database, clock).await;
    let result = recipient
        .receive_offer(direct_offer(DUPLICATE, "alpha"), clock.utc_now())
        .await
        .unwrap();
    assert_eq!(result, expected);
    // Lose each answer so the next connection must recover the durable receipt.
    let frame = recipient
        .prepare_receipts(&connection)
        .await
        .unwrap()
        .unwrap();
    let command = frame.command(clock.monotonic_now().after(MINUTE));
    assert_eq!(command.connection, connection);
    assert_eq!(command.receipts.receipts().len(), 1);
    assert_eq!(
        command
            .receipts
            .receipts()
            .first()
            .unwrap()
            .message_id
            .as_str(),
        DUPLICATE
    );
    assert_eq!(
        recipient
            .settle_receipts(frame, Some(&connection), LinkLaneDisposition::AnswerLost)
            .await
            .unwrap(),
        ReceiptFrameOutcome::RetryPending
    );
}

#[tokio::test]
async fn same_direct_message_reoffered_three_times_across_reconnects_and_restarts_hands_over_once()
{
    let root = tempfile::tempdir().unwrap();
    let database = root.path().join("machine_local.sqlite");
    let clock = before_first_mark();
    let decision = InboxDecision::Accepted;
    reconnect_and_offer(&database, &clock, InboxOfferResult::Recorded { decision }).await;
    let reconnect = Duration::from_secs(3);
    for _ in 0..2 {
        clock.advance(reconnect).unwrap();
        reconnect_and_offer(
            &database,
            &clock,
            InboxOfferResult::AlreadyDecided { decision },
        )
        .await;
    }
    let port = ScriptedNoticePort::new([
        ("alpha", vec![written(&clock)]),
        ("bravo", vec![written(&clock)]),
    ]);
    let running = start(custody_over(&database, &clock, port.clone()).await);
    clock.advance(TO_FIRST_MARK - reconnect * 2).unwrap();
    until_seen(&mut open_inbox(&database).await, DUPLICATE).await;
    let failures = stop(running).await;
    assert!(failures.is_empty(), "{failures:?}");
    assert_eq!(port.offered(), [single_notice("alpha")]);

    let mut recipient = inbox(&database, &clock).await;
    let result = recipient
        .receive_offer(direct_offer(DUPLICATE, "alpha"), clock.utc_now())
        .await
        .unwrap();
    assert_eq!(result, InboxOfferResult::AlreadyDecided { decision });
    drop(recipient);
    let mut store = open_inbox(&database).await;
    assert!(matches!(
        handoff(&mut store, DUPLICATE).await,
        DirectHandoff::Seen { .. }
    ));

    keep(&database, &clock, vec![direct_offer(CANARY, "bravo")]).await;
    let running = start(custody_over(&database, &clock, port.clone()).await);
    clock.advance(MINUTE).unwrap();
    until_seen(&mut store, CANARY).await;
    let failures = stop(running).await;
    assert!(failures.is_empty(), "{failures:?}");
    assert_eq!(port.ready_order(), ["alpha", "bravo"]);
    assert_eq!(
        port.offered(),
        [single_notice("alpha"), single_notice("bravo")]
    );
    assert_alpha_inbox(&mut store, &[(DUPLICATE, "ship it")]).await;
}

#[tokio::test]
async fn a_message_nobody_could_tell_the_session_about_is_read_twenty_minutes_later() {
    let root = tempfile::tempdir().unwrap();
    let database = root.path().join("machine_local.sqlite");
    let clock = before_first_mark();
    keep(&database, &clock, vec![direct_offer(WAITING, "alpha")]).await;
    // The session never takes input inside the message's ten-minute window.
    let port = ScriptedNoticePort::new([(
        "alpha",
        vec![ScriptedSession::NotReady(NoticeDeferred::WaitingForSession); 20],
    )]);
    let mut store = open_inbox(&database).await;
    let (mut custody, lane) =
        super::board_notice_fixtures::custody_with_lane(&database, &clock, port.clone()).await;
    let mut handover_marks = custody.observe_handover_marks();
    let running = start(custody);
    clock.advance(TO_FIRST_MARK).unwrap();
    port.wait_for_ready_calls(1).await;
    // The worker skips marks it is late for, so the last minute ends on one it waits for.
    for step in [MINUTE * 19, MINUTE] {
        let next_mark = next_mark_after(clock.now());
        handover_marks
            .wait_for(|mark| *mark >= Some(next_mark))
            .await
            .unwrap();
        clock.advance(step).unwrap();
    }
    super::wait_for_stored_handoff(
        "the message to pass its window unseen",
        async || handoff(&mut store, WAITING).await,
        |state| *state == DirectHandoff::NotSeen { reason: None },
    )
    .await;

    let recipient = AdmittedLocalSession::admitted_by_local_session_directory(session("alpha"));
    let page = running
        .calls()
        .read_inbox(recipient.clone(), 20)
        .await
        .unwrap();
    let exact = running
        .calls()
        .read_inbox_selection(
            recipient,
            InboxRead::Exact {
                message_id: WAITING.parse().unwrap(),
            },
        )
        .await
        .unwrap();
    for read in [page, exact] {
        let [message] = read.messages() else {
            panic!("expected the unseen message: {:?}", read.messages());
        };
        assert_eq!(message.message_id.as_str(), WAITING);
    }
    let failures = stop(running).await;
    assert!(failures.is_empty(), "{failures:?}");
    assert!(port.offered().is_empty());

    // "inbox to session sent is seen" (owner): the sender is owed that receipt, late or not.
    // With `ScriptedBatchLane` + `NoFlushJitter`, custody's receipt loop may already have
    // flushed and recorded the `Seen` receipt before `stop(running)` completed.
    let final_handoff = handoff(&mut store, WAITING).await;
    let receipt = match final_handoff {
        DirectHandoff::Seen {
            completed_at,
            receipt,
        } => {
            assert_eq!(completed_at, clock.utc_now());
            receipt
        }
        other => panic!("expected Seen handoff at 20-minute mark, got {other:?}"),
    };
    match receipt {
        HandoffReceiptState::Owed => assert!(store.has_handoff_receipt_owed().await.unwrap()),
        HandoffReceiptState::Recorded => {
            assert!(!store.has_handoff_receipt_owed().await.unwrap());
            assert!(
                lane.watch_receipt_commands()
                    .borrow()
                    .iter()
                    .any(|(_, command)| {
                        command.receipts.receipts().iter().any(|receipt| {
                            receipt.message_id.as_str() == WAITING
                                && matches!(
                                    receipt.kind,
                                    central_link_protocol::ReceiptKind::Seen { .. }
                                )
                        })
                    }),
                "the lane must have received Seen for the late read"
            );
        }
        HandoffReceiptState::Rejected { reason } => {
            panic!("expected Owed or Recorded Seen receipt, got Rejected({reason:?})");
        }
    }
}
