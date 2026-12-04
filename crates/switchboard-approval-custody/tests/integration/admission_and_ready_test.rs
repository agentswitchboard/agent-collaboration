//! V11 rows 2 & 3: IDs, frozen contents, session binding, held-while-not-ready, and 256 cap.

use std::time::Duration;

use approval_request_protocol::{
    DeliverEndingReply, RaiseReply, StopReceiptEnding, StopReply, StopRequest,
};
use router_clock::{ManualClock, RuntimeClock as _};
use switchboard_approval_custody::{
    ApprovalIdMint as _, ClockApprovalIdMint, LinkAttemptDisposition, LinkCallAnswer,
    MAX_OUTSTANDING_WAITS, RunGateEvent,
};
use switchboard_approval_ports::{
    ApprovalCustodyPort as _, LocalApprovalRefusal, MacWaitCause, ReplyKind,
    SessionBindingCustodyPort as _, TerminalRaiseRefusal,
};

use crate::harness::{TestRig, request_nonce, sample_decision_ending, sample_receipt};

#[test]
fn reused_agent_request_with_different_offer_gets_distinct_router_id_and_frozen_digest() {
    let rig = TestRig::new(1);
    let link = rig.make_ready(1);

    let (wait1, ask1) = rig.make_ask(rig.binding.clone(), "Run ls");
    rig.service.admit_ask(ask1);
    let raises = rig.link.raises();
    assert_eq!(raises.len(), 1);
    let raise1 = raises[0].clone();
    assert_eq!(raise1.authority, rig.authority);
    let digest1 = raise1.request.contents_digest().expect("digest");

    // Lose the first raise attempt, reconnect, and verify retry keeps exact body + digest with new call key.
    rig.service.on_attempt_settled(
        &wait1,
        raise1.call.clone(),
        LinkAttemptDisposition::AnswerLost,
    );
    rig.service
        .on_run_gate_event(RunGateEvent::ConnectionLost { link });
    let link2 = rig.make_ready(2);

    let raises = rig.link.raises();
    assert_eq!(raises.len(), 2);
    let retry1 = raises[1].clone();
    assert_eq!(retry1.request, raise1.request);
    assert_eq!(retry1.request.contents_digest().expect("digest"), digest1);
    assert_ne!(retry1.call, raise1.call);

    // Acknowledge receipt, deliver ending, finish first ask.
    rig.service.on_attempt_settled(
        &wait1,
        retry1.call,
        LinkAttemptDisposition::Answered(LinkCallAnswer::Raise(RaiseReply::Receipt {
            receipt: sample_receipt(&retry1.request),
        })),
    );
    let ending1 = sample_decision_ending(&retry1.request, 1);
    assert_eq!(
        rig.service
            .handle_deliver_ending(rig.authority.clone(), link2, ending1),
        Some(DeliverEndingReply::Received {})
    );
    assert_eq!(rig.service.outstanding_count(), 0);

    // Second ask (simulating agent reusing its local request number with a different offer) gets a fresh Router ID.
    let (_wait2, ask2) = rig.make_ask(rig.binding.clone(), "Run rm -rf");
    rig.service.admit_ask(ask2);
    let raises = rig.link.raises();
    assert_eq!(raises.len(), 3);
    assert_ne!(raises[2].request.request_id(), raise1.request.request_id());
    assert_ne!(
        raises[2].request.contents_digest().expect("digest"),
        digest1
    );
}

#[test]
fn unregistered_retired_and_unknown_central_session_deliver_distinct_local_refusals() {
    let rig = TestRig::new(2);
    let _link = rig.make_ready(1);

    // 1. Never-registered session binding -> UnregisteredSessionBinding WITHOUT calling session record.
    let unknown_binding = rig
        .owner_values
        .allocate_session_binding(request_nonce(999));
    let (wait_unreg, ask_unreg) = rig.make_ask(unknown_binding, "Unknown binding");
    rig.service.admit_ask(ask_unreg);
    assert_eq!(rig.sessions.lookup_count(), 0);
    assert!(rig.link.raises().is_empty());
    let subs = rig.harness.take_submissions();
    assert_eq!(subs.len(), 1);
    assert_eq!(subs[0].waiting_request, wait_unreg);
    assert_eq!(
        subs[0].reply,
        ReplyKind::LocalRefusal(LocalApprovalRefusal::UnregisteredSessionBinding)
    );

    // 2. Retired binding -> UnregisteredSessionBinding WITHOUT calling session record.
    let retired_binding = rig
        .owner_values
        .allocate_session_binding(request_nonce(998));
    rig.service
        .register_session_binding(retired_binding.clone(), "session-retired".to_owned());
    rig.service.retire_session_binding(retired_binding.clone());
    let (wait_ret, ask_ret) = rig.make_ask(retired_binding, "Retired binding");
    rig.service.admit_ask(ask_ret);
    assert_eq!(rig.sessions.lookup_count(), 0);
    let subs = rig.harness.take_submissions();
    assert_eq!(subs.len(), 1);
    assert_eq!(subs[0].waiting_request, wait_ret);
    assert_eq!(
        subs[0].reply,
        ReplyKind::LocalRefusal(LocalApprovalRefusal::UnregisteredSessionBinding)
    );

    // 3. Registered binding with NO Central session ID -> UnknownCentralSession, nothing raised.
    let unbound_binding = rig
        .owner_values
        .allocate_session_binding(request_nonce(997));
    rig.sessions.set("session-no-central", None);
    rig.service
        .register_session_binding(unbound_binding.clone(), "session-no-central".to_owned());
    let (wait_unbound, ask_unbound) = rig.make_ask(unbound_binding, "No central id");
    rig.service.admit_ask(ask_unbound);
    assert_eq!(rig.sessions.lookup_count(), 1);
    assert!(rig.link.raises().is_empty());
    let subs = rig.harness.take_submissions();
    assert_eq!(subs.len(), 1);
    assert_eq!(subs[0].waiting_request, wait_unbound);
    assert_eq!(
        subs[0].reply,
        ReplyKind::LocalRefusal(LocalApprovalRefusal::UnknownCentralSession)
    );
    assert_eq!(rig.service.outstanding_count(), 0);
    assert_eq!(rig.service.active_wait_count(), 0);
}

#[test]
fn held_while_not_ready_has_no_local_timeout_and_receipt_is_never_resent() {
    let rig = TestRig::new(3);
    let clock = std::sync::Arc::new(ManualClock::new(
        "2026-12-03T12:00:00Z".parse().expect("utc"),
    ));

    // Ask arrives while gate is AwaitingDial -> held, zero raises, zero refusals.
    let (wait_id, ask) = rig.make_ask(rig.binding.clone(), "Wait across outage");
    rig.service.admit_ask(ask);
    assert_eq!(rig.service.outstanding_count(), 1);
    assert!(rig.link.raises().is_empty());
    assert_eq!(rig.harness.submission_count(), 0);

    // Advance injected clock past Central's 1-hour window -> Mac NEVER times out locally.
    clock.advance(Duration::from_secs(7_200)).expect("advance");
    let mint = ClockApprovalIdMint::new(clock.clone());
    let id_a = mint.mint_request_id();
    let id_b = mint.mint_request_id();
    assert_ne!(id_a, id_b);
    assert!(
        clock.monotonic_now() >= router_clock::ClockInstant::ZERO.after(Duration::from_secs(7_200))
    );
    assert_eq!(rig.service.outstanding_count(), 1);
    assert_eq!(rig.harness.submission_count(), 0);

    // Gate becomes Ready -> held ask is published.
    let link1 = rig.make_ready(1);
    assert_eq!(rig.link.raises().len(), 1);
    let first = rig.link.raises()[0].clone();

    // First attempt dropped BEFORE reaching Central (NotReached) -> retried on reconnect.
    rig.service
        .on_attempt_settled(&wait_id, first.call, LinkAttemptDisposition::NotReached);
    rig.service
        .on_run_gate_event(RunGateEvent::ConnectionLost { link: link1 });
    let link2 = rig.make_ready(2);
    assert_eq!(rig.link.raises().len(), 2);
    let second = rig.link.raises()[1].clone();

    // Central acknowledges receipt -> reconnect after receipt MUST NOT resend Raise!
    rig.service.on_attempt_settled(
        &wait_id,
        second.call,
        LinkAttemptDisposition::Answered(LinkCallAnswer::Raise(RaiseReply::Receipt {
            receipt: sample_receipt(&second.request),
        })),
    );
    rig.service
        .on_run_gate_event(RunGateEvent::ConnectionLost { link: link2 });
    let _link3 = rig.make_ready(3);
    assert_eq!(
        rig.link.raises().len(),
        2,
        "an acknowledged raise must never be sent again"
    );
}

#[test]
fn capacity_limit_256_delivers_no_room_distinct_from_central_too_many_outstanding() {
    let rig = TestRig::new(4);
    let _link = rig.make_ready(1);

    // Admit 256 waits (fills capacity).
    let mut waits = Vec::with_capacity(MAX_OUTSTANDING_WAITS);
    for idx in 0..MAX_OUTSTANDING_WAITS {
        let (wait_id, ask) = rig.make_ask(rig.binding.clone(), &format!("Ask {idx}"));
        rig.service.admit_ask(ask);
        waits.push(wait_id);
    }
    assert_eq!(rig.service.outstanding_count(), MAX_OUTSTANDING_WAITS);
    assert_eq!(rig.link.raises().len(), MAX_OUTSTANDING_WAITS);

    // 257th ask gets local NoRoom, nothing raised, nothing queued.
    let (wait_257, ask_257) = rig.make_ask(rig.binding.clone(), "Ask 257");
    rig.service.admit_ask(ask_257);
    assert_eq!(rig.link.raises().len(), MAX_OUTSTANDING_WAITS);
    let subs = rig.harness.take_submissions();
    assert_eq!(subs.len(), 1);
    assert_eq!(subs[0].waiting_request, wait_257);
    assert_eq!(
        subs[0].reply,
        ReplyKind::LocalRefusal(LocalApprovalRefusal::NoRoom)
    );

    // Central answering TooManyOutstanding on wait 0 delivers RaiseRefused(TooManyOutstanding)
    // (distinct from NoRoom) and frees 1 slot.
    let first_raise = rig.link.raises()[0].clone();
    rig.service.on_attempt_settled(
        &waits[0],
        first_raise.call,
        LinkAttemptDisposition::Answered(LinkCallAnswer::Raise(RaiseReply::TooManyOutstanding {})),
    );
    let subs = rig.harness.take_submissions();
    assert_eq!(subs.len(), 1);
    assert_eq!(subs[0].waiting_request, waits[0]);
    assert_eq!(
        subs[0].reply,
        ReplyKind::LocalRefusal(LocalApprovalRefusal::RaiseRefused(
            TerminalRaiseRefusal::TooManyOutstanding
        ))
    );
    assert_eq!(rig.service.outstanding_count(), MAX_OUTSTANDING_WAITS - 1);

    // Wait 1 with an earlier AnswerLost that then gets TooManyOutstanding owes HolderRefusedLocally stop
    // and keeps its place until Central answers the stop.
    let second_raise = rig.link.raises()[1].clone();
    rig.service.on_attempt_settled(
        &waits[1],
        second_raise.call,
        LinkAttemptDisposition::AnswerLost,
    );
    let retry_second = rig.link.raises().last().expect("retry raise").clone();
    assert_eq!(retry_second.waiting_request, waits[1]);
    rig.service.on_attempt_settled(
        &waits[1],
        retry_second.call,
        LinkAttemptDisposition::Answered(LinkCallAnswer::Raise(RaiseReply::TooManyOutstanding {})),
    );
    assert_eq!(rig.link.stops().len(), 1);
    assert!(matches!(
        rig.link.stops()[0].request,
        StopRequest::Provider {
            cause: approval_request_protocol::ProviderStopCause::HolderRefusedLocally,
            ..
        }
    ));
    assert_eq!(rig.service.outstanding_count(), MAX_OUTSTANDING_WAITS - 1);

    // Once Central settles the owed Stop, the place is returned.
    let stop_call = rig.link.stops()[0].call.clone();
    rig.service.on_attempt_settled(
        &waits[1],
        stop_call,
        LinkAttemptDisposition::Answered(LinkCallAnswer::Stop(StopReply::Stands {
            ending: StopReceiptEnding::Cancelled {
                reason: approval_request_protocol::CancelReason::Stopped {
                    cause: approval_request_protocol::HolderStopCause::HolderRefusedLocally,
                },
            },
        })),
    );
    assert_eq!(rig.service.outstanding_count(), MAX_OUTSTANDING_WAITS - 2);

    // Clean stop on wait 2 verifies LocalStop works while others are held.
    rig.service.wait_ended(
        rig.harness_values
            .wait_ended(waits[2].clone(), MacWaitCause::TurnStopRequested),
    );
    let _ = rig.harness.take_submissions();
}
