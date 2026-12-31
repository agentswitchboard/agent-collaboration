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

use router_clock::ClockNow as _;
use std::{
    future::Future,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

use central_link_client::WelcomeClockAnchor;
use central_link_protocol::ReplyPayload;
use collaboration_central_tokio::test_support::start_machine_link_fixture;
use router_clock::{ManualClock, RuntimeClock};
use runtime_primitives::{Clock, SyncTime};
use switchboard_machine_core_store::{
    DirectHandoff, HandoffReceiptState, InboxStore, MACHINE_LOCAL_DATABASE, MachineLocalStore,
    NoticeRefusalReason,
};
use switchboard_message_custody::{
    custody_task::CustodyTaskEvent,
    flush_clock::{FlushJitter, MachineFlushJitter, wake_for_mark},
    flush_marks::next_mark_after,
    recipient_sessions::{RecipientSessionAnswer, RecipientSessionDirectory},
};
use switchboard_message_system::{
    CloseReport,
    test_support::{
        AdmittedLocalSession, DirectMessageWrite, EPOCH, KnownRecipient, MessageSendOutcome,
        MessageToolResult, MessageUnitPort, message_send_text, message_status_text,
    },
};
use tokio::sync::{mpsc, watch};
use workspace_ids::{RequestId, SessionId};
use workspace_model::central_mail::{CentralMailAnswer, CentralMailResult};

use super::{
    managed_prompt_fixture::{ManagedPromptPort, NoticeResultScript},
    message_unit_fixture::{enroll_mac, start_mac},
};

mod support;

pub(super) use support::move_clock;
use support::{
    assert_quiet_notice_mark, assert_sender_words, handoff_row, observe_handoff, read_inbox_once,
    read_inbox_page, run_receipt_turn,
};

const SENDER_REQUEST: &str = "019f0000-0000-7000-8000-00000000cd13";
const MESSAGE_TEXT: &str = "First direct message between the two local Macs";
const NOTICE_TEXT: &str = "You have 1 new message. Read them with message_inbox.";
const CENTRAL_AWAITING_KEEP: &str =
    "Central has no delivery confirmation from the recipient's Mac.";
const DELIVERED_WORDS: &str = "Delivered to the recipient's Mac.";
const SEEN_WORDS: &str = "Seen: the recipient session was told or has read it.";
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
async fn first_message_local_two_macs_a_message_read_before_its_notice_is_seen_without_one() {
    first_message_local(FirstMessageCase::ReadBeforeNotice).await;
}

#[tokio::test]
async fn first_message_local_read_while_closed_records_seen_without_a_notice() {
    first_message_local(FirstMessageCase::ReadWhileClosed).await;
}

#[tokio::test]
async fn first_message_local_read_after_reopen_records_seen_without_a_notice() {
    first_message_local(FirstMessageCase::ReadAfterReopen).await;
}

#[tokio::test]
async fn first_message_local_two_macs_prompt_required_retries_at_the_next_notice_mark() {
    first_message_local(FirstMessageCase::PromptRequiredThenWrite).await;
}

#[tokio::test]
async fn first_message_local_two_macs_reading_after_the_window_owes_the_sender_seen() {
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
    ReadWhileClosed,
    ReadAfterReopen,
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
        let expiry = handoff_row(&mut inbox, message_id)
            .await
            .unwrap()
            .expires_at;
        clock
            .advance_to(SyncTime::from_unix_millis(expiry.timestamp_millis()))
            .unwrap();
        let told = mac_a
            .front
            .request_status(&sender, request_id.clone())
            .await
            .unwrap();
        assert!(!message_status_text(&MessageToolResult::Returned(told)).contains(SEEN_WORDS));
        // The session reads it through the public inbox, although its window has passed
        // without a notice, so the sender is owed Seen (owner, 25 December 2026). The jump
        // over the window leaves this fixture's link down; that Central takes the late
        // receipt is fleet-mail's generated deadline test.
        // The worker skips marks it is late for, so the message passes its window unseen at the
        // first mark the worker waits for after the jump.
        let next_wake = clock.wall_deadline(next_mark_after(clock.now()));
        clock.not_due_check_now(next_wake).await;
        move_clock(&clock, next_wake);
        observe_handoff(&mut inbox, message_id, |state| {
            state == DirectHandoff::NotSeen { reason: None }
        })
        .await;
        read_inbox_once(&mac_b.front, &recipient, message_id, sender.address()).await;
        observe_handoff(&mut inbox, message_id, |state| {
            matches!(state, DirectHandoff::Seen { .. })
        })
        .await;
        assert!(inbox.has_handoff_receipt_owed().await.unwrap());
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
        assert!(page.resolved_senders.is_empty());
        assert!(page.messages.is_empty(), "{:?}", page.messages);
        assert_eq!(mac_a.system.close().await, CloseReport::Closed);
        assert_eq!(mac_b.system.close().await, CloseReport::Closed);
        central.close().await.unwrap();
        return;
    }

    if matches!(
        journey,
        FirstMessageCase::ReadWhileClosed | FirstMessageCase::ReadAfterReopen
    ) {
        support::close_before_inbox_read(
            &central,
            &mac_b.system,
            &recipient,
            &mut inbox,
            message_id,
            matches!(journey, FirstMessageCase::ReadAfterReopen),
        )
        .await;
    }

    if matches!(
        journey,
        FirstMessageCase::ReadBeforeNotice
            | FirstMessageCase::ReadWhileClosed
            | FirstMessageCase::ReadAfterReopen
    ) {
        // "inbox to session sent is seen" (owner, messages/D11): the session has the
        // text, so its sender hears that and no notice follows.
        read_inbox_once(&mac_b.front, &recipient, message_id, sender.address()).await;
        observe_handoff(&mut inbox, message_id, |state| {
            matches!(state, DirectHandoff::Seen { .. })
        })
        .await;
        enabled.store(true, Ordering::SeqCst);
        let read_mark = next_mark_after(clock.now());
        run_receipt_turn(&clock, anchor, &recipient_mac, read_mark, &mut mac_b.events).await;
        assert_sender_words(&mac_a.front, &sender, &request_id, message_id, SEEN_WORDS).await;
        assert!(matches!(
            handoff_row(&mut inbox, message_id).await.unwrap().handoff,
            DirectHandoff::Seen {
                receipt: HandoffReceiptState::Recorded,
                ..
            }
        ));
        assert_quiet_notice_mark(&clock, &mut written).await;
        assert_eq!(takes.load(Ordering::SeqCst), 0);
        read_inbox_once(&mac_b.front, &recipient, message_id, sender.address()).await;
        if matches!(journey, FirstMessageCase::ReadBeforeNotice) {
            support::reply_using_inbox_address(
                &clock,
                anchor,
                &mut mac_b,
                &recipient,
                message_id,
                &mac_a.front,
                &sender,
            )
            .await;
        }
        assert_eq!(mac_a.system.close().await, CloseReport::Closed);
        assert_eq!(mac_b.system.close().await, CloseReport::Closed);
        central.close().await.unwrap();
        return;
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
            read_inbox_once(&mac_b.front, &recipient, message_id, sender.address()).await;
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
    // A message that reached the session, or may have, stays readable (messages/D5).
    if matches!(notice_result, NoticeResultScript::HoldAfterWriterTake) {
        assert_eq!(
            handoff_row(&mut inbox, message_id).await.unwrap().handoff,
            DirectHandoff::NotKnown
        );
        assert_sender_words(
            &mac_a.front,
            &sender,
            &request_id,
            message_id,
            DELIVERED_WORDS,
        )
        .await;
    }
    read_inbox_once(&mac_b.front, &recipient, message_id, sender.address()).await;
    // Whether its notice arrived or was lost, the session has the text now.
    observe_handoff(&mut inbox, message_id, |state| {
        matches!(state, DirectHandoff::Seen { .. })
    })
    .await;
    assert_eq!(takes.load(Ordering::SeqCst), expected_takes);
    assert!(written.try_recv().is_err());

    assert_eq!(mac_a.system.close().await, CloseReport::Closed);
    assert_eq!(mac_b.system.close().await, CloseReport::Closed);
    central.close().await.unwrap();
}
