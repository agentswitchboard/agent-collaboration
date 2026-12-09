//! Two message systems and native Tokio Central share one manual clock.
//! The tests enter at MessageFront with fixture-built AdmittedLocalSession values, below
//! MessageOperations, V0MessageAdmission, and MCP/CLI. Each Mac's enrollment is written
//! directly into its store with a fixture bearer. The recipient directory and managed
//! notice port are fixtures. Sign-in, Cloudflare, and the ACP Claude transport are outside
//! this journey. PR 411's Host tests exercise the ACP step separately.

#![expect(
    clippy::panic,
    reason = "The integration fixture reports the exact unexpected wire or tool outcome."
)]

use std::{
    future::Future,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

use central_link_client::WelcomeClockAnchor;
use central_link_protocol::{ReceiptResult, ReplyPayload};
use collaboration_central_tokio::test_support::start_machine_link_fixture;
use router_clock::{ClockInstant, ManualClock, RuntimeClock};
use runtime_primitives::{Clock, SyncTime};
use switchboard_machine_core_store::{
    DirectHandoff, DirectHandoffRow, HandoffReceiptState, InboxStore, MACHINE_LOCAL_DATABASE,
    MachineLocalStore, NoticeRefusalReason,
};
use switchboard_message_custody::{
    custody_task::CustodyTaskEvent,
    flush_clock::{FlushJitter, MachineFlushJitter, wake_for_mark},
    flush_marks::next_mark_after,
    handover_notice::ClaimedNotice,
    receipt_delivery::ReceiptFrameOutcome,
    recipient_sessions::{RecipientSessionAnswer, RecipientSessionDirectory},
};
use switchboard_message_system::{
    CloseReport, MessageFront,
    test_support::{
        AdmittedLocalSession, DirectMessageWrite, EPOCH, EnrolledFixtureMac, KnownRecipient,
        MessageInboxPage, MessageInboxRead, MessageSendOutcome, MessageToolResult, MessageUnitPort,
        MessageWriteStatus, message_inbox_text, message_send_text, message_status_text,
    },
};
use tokio::sync::{mpsc, watch};
use workspace_ids::{MessageId, RequestId, SessionId};
use workspace_model::central_mail::{CentralMailAnswer, CentralMailResult};

use super::{
    custody_journey::next_receipt,
    managed_prompt_fixture::{ManagedPromptPort, NoticeResultScript},
    message_unit_fixture::{enroll_mac, start_mac},
};

const SENDER_REQUEST: &str = "019f0000-0000-7000-8000-00000000cd13";
const MESSAGE_TEXT: &str = "First direct message between the two local Macs";
const NOTICE_TEXT: &str = "You have 1 new message. Read them with message_inbox.";
const CENTRAL_AWAITING_KEEP: &str =
    "Central has no delivery confirmation from the recipient's Mac.";
const DELIVERED_WORDS: &str = "Delivered to the recipient's Mac.";
const SEEN_WORDS: &str = "Seen: the recipient session was told.";
const CANNOT_STEER_WORDS: &str = "Refused by the recipient's Mac: the session was in a turn and its harness cannot take a message mid-turn, so nothing was kept. Send again after that turn ends; an idle session starts a turn with the notice.";

struct HeldRecipientLookup {
    session_id: SessionId,
    may_keep: watch::Receiver<bool>,
}

impl RecipientSessionDirectory for HeldRecipientLookup {
    fn query_recipient_session<'lookup>(
        &'lookup self,
        session_id: &'lookup SessionId,
    ) -> Pin<Box<dyn Future<Output = RecipientSessionAnswer> + Send + 'lookup>> {
        Box::pin(async move {
            if session_id != &self.session_id {
                return RecipientSessionAnswer::UnknownSession;
            }
            if self
                .may_keep
                .clone()
                .wait_for(|allowed| *allowed)
                .await
                .is_ok()
            {
                RecipientSessionAnswer::KnownOnce
            } else {
                RecipientSessionAnswer::CouldNotTell
            }
        })
    }
}

#[tokio::test]
async fn first_message_local_two_macs_reports_one_notice_and_a_seen_receipt() {
    first_message_local(FirstMessageCase::NoticeThenRead).await;
}

#[tokio::test]
async fn first_message_local_two_macs_restart_does_not_repeat_an_unconfirmed_notice() {
    first_message_local(FirstMessageCase::RestartDuringNotice).await;
}

#[tokio::test]
async fn first_message_local_two_macs_can_read_a_seen_message_after_the_delivery_window() {
    first_message_local(FirstMessageCase::ReadAfterDeliveryWindow).await;
}

#[tokio::test]
async fn first_message_local_two_macs_reading_while_waiting_stays_delivered_until_the_notice() {
    first_message_local(FirstMessageCase::ReadBeforeNotice).await;
}

#[tokio::test]
async fn first_message_local_two_macs_prompt_required_retries_at_the_next_notice_mark() {
    first_message_local(FirstMessageCase::PromptRequiredThenWrite).await;
}

#[tokio::test]
async fn first_message_local_two_macs_hides_an_unseen_message_once_it_expires() {
    first_message_local(FirstMessageCase::ExpiredUnseen).await;
}

#[tokio::test]
async fn first_message_local_two_macs_cannot_steer_tells_the_sender_refused_and_holds_nothing() {
    first_message_local(FirstMessageCase::CannotSteerRefusal).await;
}

#[tokio::test]
async fn first_message_local_two_macs_a_steer_refused_after_the_take_tells_the_sender_refused() {
    first_message_local(FirstMessageCase::SteerRefusedAfterTake).await;
}

#[derive(Clone, Copy)]
enum FirstMessageCase {
    NoticeThenRead,
    RestartDuringNotice,
    ReadAfterDeliveryWindow,
    ReadBeforeNotice,
    PromptRequiredThenWrite,
    ExpiredUnseen,
    CannotSteerRefusal,
    SteerRefusedAfterTake,
}

async fn first_message_local(journey: FirstMessageCase) {
    let clock = Arc::new(ManualClock::new(EPOCH.parse().unwrap()));
    let central = start_machine_link_fixture(clock.clone()).await.unwrap();
    let sender_mac = enroll_mac(
        &central,
        "sender-mac",
        "019f0000-0000-7000-8000-00000000cd11".parse().unwrap(),
    )
    .await;
    let recipient_mac = enroll_mac(
        &central,
        "managed-claude",
        "019f0000-0000-7000-8000-00000000cd12".parse().unwrap(),
    )
    .await;
    assert_ne!(
        sender_mac.address.machine_id,
        recipient_mac.address.machine_id
    );
    let sender =
        AdmittedLocalSession::admitted_by_local_session_directory(sender_mac.address.clone());
    let recipient =
        AdmittedLocalSession::admitted_by_local_session_directory(recipient_mac.address.clone());
    let (may_keep, allowed) = watch::channel(false);
    let directory = Arc::new(HeldRecipientLookup {
        session_id: recipient.address().session_id.clone(),
        may_keep: allowed,
    });
    let (offers, mut written) = mpsc::unbounded_channel();
    let enabled = Arc::new(AtomicBool::new(false));
    let takes = Arc::new(AtomicUsize::new(0));
    let notice_result = match journey {
        FirstMessageCase::RestartDuringNotice => NoticeResultScript::HoldAfterWriterTake,
        FirstMessageCase::PromptRequiredThenWrite => NoticeResultScript::PromptRequiredThenWrite,
        FirstMessageCase::CannotSteerRefusal => NoticeResultScript::CannotSteer,
        FirstMessageCase::SteerRefusedAfterTake => NoticeResultScript::SteerRefusedAfterTake,
        _ => NoticeResultScript::ReturnWriterTake,
    };
    let port = Arc::new(ManagedPromptPort {
        clock: clock.clone(),
        enabled: enabled.clone(),
        calls: takes.clone(),
        offers,
        result: notice_result,
        outcome_entries: Arc::default(),
    });
    let mut mac_a = start_mac(
        &sender_mac,
        &central,
        Arc::new(KnownRecipient(sender.address().session_id.clone())),
        None,
        &[],
    )
    .await;
    let mut mac_b = start_mac(
        &recipient_mac,
        &central,
        directory.clone(),
        Some(port.clone()),
        &[],
    )
    .await;
    let observer = MachineLocalStore::open(&recipient_mac.root().join(MACHINE_LOCAL_DATABASE))
        .await
        .unwrap();
    let mut inbox = InboxStore::new(observer);
    let anchor = WelcomeClockAnchor {
        central_time: clock.utc_now(),
        observed_at: clock.monotonic_now(),
    };
    let request_id: RequestId = SENDER_REQUEST.parse().unwrap();

    let submitted = mac_a
        .front
        .submit(
            &sender,
            DirectMessageWrite {
                request_id: request_id.clone(),
                to: recipient.address().clone(),
                body: MESSAGE_TEXT.to_owned().try_into().unwrap(),
            },
        )
        .await
        .unwrap();
    let MessageSendOutcome::InOutbox { flush_at, .. } = &submitted else {
        panic!("send was not admitted to the outbox: {submitted:?}");
    };
    let send_mark = SyncTime::from_unix_millis(flush_at.timestamp_millis());
    assert_eq!(
        message_send_text(&MessageToolResult::Returned(submitted)),
        format!("In outbox. Leaves at 2030-03-17T17:47:00+00:00.\nRequest id {request_id}.")
    );
    let in_outbox = mac_a
        .front
        .request_status(&sender, request_id.clone())
        .await
        .unwrap();
    assert_eq!(
        message_status_text(&MessageToolResult::Returned(in_outbox)),
        "In outbox. Leaves at 2030-03-17T17:47:00+00:00."
    );

    let send_wake = wake_for_mark(
        anchor,
        send_mark,
        MachineFlushJitter::new(&sender_mac.address.machine_id).jitter_millis(send_mark),
    );
    clock.not_due_check_now(send_wake).await;
    move_clock(&clock, send_wake);
    let CustodyTaskEvent::Flush(flush) = mac_a.events.recv().await.unwrap() else {
        panic!("expected A to flush the outbox at its mark");
    };
    assert!(flush.issues.is_empty(), "{:?}", flush.issues);
    let [answer] = flush.answered.as_slice() else {
        panic!("expected one checked Central answer");
    };
    assert_eq!(answer.request, request_id);
    let ReplyPayload::Mail(CentralMailResult::Done(CentralMailAnswer::Queued { message_id })) =
        &answer.reply
    else {
        panic!("Central did not accept the exact write: {:?}", answer.reply);
    };
    assert_sender_words(
        &mac_a.front,
        &sender,
        &request_id,
        message_id,
        CENTRAL_AWAITING_KEEP,
    )
    .await;

    may_keep.send_replace(true);
    observe_handoff(&mut inbox, message_id, |state| {
        state == DirectHandoff::Waiting
    })
    .await;
    run_receipt_turn(&clock, anchor, &recipient_mac, send_mark, &mut mac_b.events).await;
    assert_sender_words(
        &mac_a.front,
        &sender,
        &request_id,
        message_id,
        DELIVERED_WORDS,
    )
    .await;

    if matches!(journey, FirstMessageCase::ExpiredUnseen) {
        // R24 / MG-2 through the public inbox: shown while it can still
        // reach the session, hidden once it expired without a send.
        let shown = read_inbox_page(&mac_b.front, &recipient).await;
        assert_inbox_words(&shown, message_id);
        let expiry = handoff_row(&mut inbox, message_id)
            .await
            .unwrap()
            .expires_at;
        clock
            .advance_to(SyncTime::from_unix_millis(expiry.timestamp_millis()))
            .unwrap();
        let hidden = read_inbox_page(&mac_b.front, &recipient).await;
        assert!(hidden.messages.is_empty(), "{:?}", hidden.messages);
        assert_eq!(takes.load(Ordering::SeqCst), 0);
        assert!(written.try_recv().is_err());
        assert_eq!(mac_a.system.close().await, CloseReport::Closed);
        assert_eq!(mac_b.system.close().await, CloseReport::Closed);
        central.close().await.unwrap();
        return;
    }

    if matches!(
        journey,
        FirstMessageCase::CannotSteerRefusal | FirstMessageCase::SteerRefusedAfterTake
    ) {
        enabled.store(true, Ordering::SeqCst);
        let notice_mark = next_mark_after(clock.now());
        move_clock(&clock, clock.wall_deadline(notice_mark));
        let notice = written.recv().await.unwrap();
        assert_eq!(notice.target(), recipient.address());
        // The offer follows the durable Writing claim, so the write's own outcome
        // ends Writing; wait only for that, then require the refusal. Any other
        // settled state, Waiting included, fails here instead of hanging.
        observe_handoff(&mut inbox, message_id, |state| {
            !matches!(state, DirectHandoff::Writing { .. })
        })
        .await;
        let settled = handoff_row(&mut inbox, message_id).await.unwrap().handoff;
        assert!(
            matches!(
                settled,
                DirectHandoff::NoticeRefused {
                    reason: NoticeRefusalReason::CannotSteer,
                    ..
                }
            ),
            "the refusal must be owed to the sender, got {settled:?}"
        );
        run_receipt_turn(
            &clock,
            anchor,
            &recipient_mac,
            notice_mark,
            &mut mac_b.events,
        )
        .await;
        assert_sender_words(
            &mac_a.front,
            &sender,
            &request_id,
            message_id,
            CANNOT_STEER_WORDS,
        )
        .await;
        assert_eq!(
            handoff_row(&mut inbox, message_id).await.unwrap().handoff,
            DirectHandoff::NoticeRefused {
                reason: NoticeRefusalReason::CannotSteer,
                receipt: HandoffReceiptState::Recorded,
            }
        );
        // Nothing is held: no second notice, and the session never reads it.
        assert_quiet_notice_mark(&clock, &mut written).await;
        assert_eq!(takes.load(Ordering::SeqCst), 1);
        let page = read_inbox_page(&mac_b.front, &recipient).await;
        assert!(page.messages.is_empty(), "{:?}", page.messages);
        assert_eq!(mac_a.system.close().await, CloseReport::Closed);
        assert_eq!(mac_b.system.close().await, CloseReport::Closed);
        central.close().await.unwrap();
        return;
    }

    if matches!(journey, FirstMessageCase::ReadBeforeNotice) {
        // messages/D11: reading the inbox is not a send into the session.
        read_inbox_once(&mac_b.front, &recipient, message_id).await;
        assert_eq!(
            handoff_row(&mut inbox, message_id).await.unwrap().handoff,
            DirectHandoff::Waiting
        );
        assert!(!inbox.has_handoff_receipt_owed().await.unwrap());
        assert_sender_words(
            &mac_a.front,
            &sender,
            &request_id,
            message_id,
            DELIVERED_WORDS,
        )
        .await;
    }

    enabled.store(true, Ordering::SeqCst);
    let notice_mark = next_mark_after(clock.now());
    move_clock(&clock, clock.wall_deadline(notice_mark));
    let notice = written.recv().await.unwrap();
    assert_eq!(notice.target(), recipient.address());
    assert_eq!(notice.count(), 1);
    assert_eq!(notice.text(), NOTICE_TEXT);

    let (seen_mark, expected_takes) =
        if matches!(notice_result, NoticeResultScript::PromptRequiredThenWrite) {
            observe_handoff(&mut inbox, message_id, |state| {
                !matches!(state, DirectHandoff::Writing { .. })
            })
            .await;
            assert_eq!(
                handoff_row(&mut inbox, message_id).await.unwrap().handoff,
                DirectHandoff::Waiting
            );
            assert_sender_words(
                &mac_a.front,
                &sender,
                &request_id,
                message_id,
                DELIVERED_WORDS,
            )
            .await;
            let next_mark = next_mark_after(clock.now());
            let next_wake = clock.wall_deadline(next_mark);
            clock.not_due_check_now(next_wake).await;
            assert!(written.try_recv().is_err());
            move_clock(&clock, next_wake);
            let retry = written.recv().await.unwrap();
            assert_eq!(retry.target(), notice.target());
            assert_eq!(retry.text(), notice.text());
            assert_ne!(retry.attempt(), notice.attempt());
            (next_mark, 2)
        } else {
            (notice_mark, 1)
        };
    match notice_result {
        NoticeResultScript::ReturnWriterTake | NoticeResultScript::PromptRequiredThenWrite => {
            observe_handoff(&mut inbox, message_id, |state| {
                matches!(state, DirectHandoff::Seen { .. })
            })
            .await;
            run_receipt_turn(&clock, anchor, &recipient_mac, seen_mark, &mut mac_b.events).await;
            assert_sender_words(&mac_a.front, &sender, &request_id, message_id, SEEN_WORDS).await;
        }
        NoticeResultScript::HoldAfterWriterTake => {
            assert!(matches!(
                handoff_row(&mut inbox, message_id).await.unwrap().handoff,
                DirectHandoff::Writing { .. }
            ));
            read_inbox_once(&mac_b.front, &recipient, message_id).await;
            assert!(matches!(
                handoff_row(&mut inbox, message_id).await.unwrap().handoff,
                DirectHandoff::Writing { .. }
            ));
            assert_eq!(mac_b.system.close().await, CloseReport::Closed);
            mac_b = start_mac(&recipient_mac, &central, directory, Some(port), &[]).await;
            observe_handoff(&mut inbox, message_id, |state| {
                !matches!(state, DirectHandoff::Writing { .. })
            })
            .await;
            assert_eq!(
                handoff_row(&mut inbox, message_id).await.unwrap().handoff,
                DirectHandoff::NotKnown
            );
            assert_quiet_notice_mark(&clock, &mut written).await;
            assert_eq!(
                takes.load(Ordering::SeqCst),
                1,
                "recovered Writing must suppress a second writer take"
            );
            assert!(written.try_recv().is_err());
        }
        NoticeResultScript::CannotSteer | NoticeResultScript::SteerRefusedAfterTake => {
            panic!("the refusal journeys settle before the shared notice path")
        }
    }

    if matches!(journey, FirstMessageCase::ReadAfterDeliveryWindow) {
        let expiry = handoff_row(&mut inbox, message_id)
            .await
            .unwrap()
            .expires_at;
        clock
            .advance_to(SyncTime::from_unix_millis(expiry.timestamp_millis() + 1))
            .unwrap();
        assert!(clock.utc_now() > expiry);
    }
    // A message that reached the session, or may have, stays readable; reading
    // it changes nothing (messages/D5, D11).
    read_inbox_once(&mac_b.front, &recipient, message_id).await;
    if matches!(notice_result, NoticeResultScript::HoldAfterWriterTake) {
        assert_eq!(
            handoff_row(&mut inbox, message_id).await.unwrap().handoff,
            DirectHandoff::NotKnown
        );
        assert!(!inbox.has_handoff_receipt_owed().await.unwrap());
        assert_sender_words(
            &mac_a.front,
            &sender,
            &request_id,
            message_id,
            DELIVERED_WORDS,
        )
        .await;
    }
    assert_eq!(takes.load(Ordering::SeqCst), expected_takes);
    assert!(written.try_recv().is_err());

    assert_eq!(mac_a.system.close().await, CloseReport::Closed);
    assert_eq!(mac_b.system.close().await, CloseReport::Closed);
    central.close().await.unwrap();
}

async fn read_inbox_page(
    front: &MessageFront,
    recipient: &AdmittedLocalSession,
) -> MessageInboxPage {
    front
        .read_inbox(recipient, MessageInboxRead::from_arguments(None).unwrap())
        .await
        .unwrap()
}

async fn read_inbox_once(
    front: &MessageFront,
    recipient: &AdmittedLocalSession,
    message_id: &MessageId,
) {
    let shown = read_inbox_page(front, recipient).await;
    assert_inbox_words(&shown, message_id);
}

async fn assert_sender_words(
    front: &MessageFront,
    sender: &AdmittedLocalSession,
    request: &RequestId,
    message: &MessageId,
    delivery_words: &str,
) {
    let status = front.request_status(sender, request.clone()).await.unwrap();
    assert!(
        matches!(&status, MessageWriteStatus::Answered { message_id, .. } if message_id == message)
    );
    assert_eq!(
        message_status_text(&MessageToolResult::Returned(status)),
        format!("Accepted by central. Message id {message}.\n{delivery_words}")
    );
}

fn assert_inbox_words(page: &MessageInboxPage, message: &MessageId) {
    let [shown] = page.messages.as_slice() else {
        panic!("expected one message in B's inbox: {:?}", page.messages);
    };
    assert_eq!(&shown.message_id, message);
    assert_eq!(
        message_inbox_text(&MessageToolResult::Returned(page.clone())),
        format!(
            "{} · {message}\n{MESSAGE_TEXT}",
            shown.created_at.to_rfc3339(),
        )
    );
}

async fn handoff_row(inbox: &mut InboxStore, message: &MessageId) -> Option<DirectHandoffRow> {
    let scan = inbox.scan_direct_handoffs().await.unwrap();
    assert!(scan.corrupt_rows.is_empty());
    scan.healthy
        .into_iter()
        .find(|row| &row.message_id == message)
}

async fn observe_handoff(
    inbox: &mut InboxStore,
    message: &MessageId,
    wanted: impl Fn(DirectHandoff) -> bool,
) {
    // The durable row is read through an independent SQLite connection. Its commit watch
    // belongs to that connection, so each asynchronous read checks the shared database instead.
    loop {
        if handoff_row(inbox, message)
            .await
            .is_some_and(|row| wanted(row.handoff))
        {
            return;
        }
    }
}

pub(super) fn move_clock(clock: &ManualClock, deadline: ClockInstant) {
    clock
        .advance(deadline.saturating_duration_since(clock.monotonic_now()))
        .unwrap();
}

async fn assert_quiet_notice_mark(
    clock: &ManualClock,
    written: &mut mpsc::UnboundedReceiver<ClaimedNotice>,
) -> SyncTime {
    let mark = next_mark_after(clock.now());
    move_clock(clock, clock.wall_deadline(mark));
    let following_wake = clock.wall_deadline(next_mark_after(mark));
    tokio::select! {
        biased;
        notice = written.recv() => panic!("a settled notice reached the writer: {}", notice.unwrap().text()),
        () = clock.not_due_check_now(following_wake) => {}
    }
    mark
}

async fn run_receipt_turn(
    clock: &ManualClock,
    anchor: WelcomeClockAnchor,
    mac: &EnrolledFixtureMac,
    mark: SyncTime,
    events: &mut mpsc::UnboundedReceiver<CustodyTaskEvent>,
) {
    let jitter = MachineFlushJitter::new(&mac.address.machine_id);
    move_clock(
        clock,
        wake_for_mark(anchor, mark, jitter.jitter_millis(mark)),
    );
    let following_mark = next_mark_after(mark);
    let following_wake =
        wake_for_mark(anchor, following_mark, jitter.jitter_millis(following_mark));
    let last_mark = next_mark_after(following_mark);
    let last_wake = wake_for_mark(anchor, last_mark, jitter.jitter_millis(last_mark));
    // Keep or Seen may land on either side of B's receipt wake. Wait for the current
    // answer or for B to arm the following mark before moving past the open window.
    // If B arms the mark after that with no answer, the owed receipt was never sent.
    let outcome = tokio::select! {
        biased;
        outcome = next_receipt(events) => outcome,
        () = clock.not_due_check_now(following_wake) => {
            move_clock(clock, following_wake);
            tokio::select! {
                biased;
                outcome = next_receipt(events) => outcome,
                () = clock.not_due_check_now(last_wake) => {
                    panic!("no receipt frame was confirmed on the two receipt marks after {mark:?}")
                }
            }
        }
    };
    assert_eq!(
        outcome,
        ReceiptFrameOutcome::Confirmed {
            results: vec![ReceiptResult::Recorded]
        }
    );
}
