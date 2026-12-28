//! V11 rows 2 & 3: IDs, frozen contents, session binding, held-while-not-ready, and uncapped waits.

use std::time::Duration;

use approval_request_protocol::{
    DeliverEndingReply, RaiseReply, StopReceiptEnding, StopReply, StopRequest,
};
use router_clock::{ManualClock, RuntimeClock as _};
use switchboard_approval_custody::{
    ApprovalCustodyLinkCallbacks as _, ClockApprovalIdMint, LinkAttemptDisposition, LinkCallAnswer,
    RunGateEvent,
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
    let clock = std::sync::Arc::new(ManualClock::new(
        "2026-12-03T12:00:00Z".parse().expect("utc"),
    ));
    let (harness_values, custody_values, owner_values) =
        switchboard_approval_ports::approval_value_builders();
    let harness_values = std::sync::Arc::new(harness_values);
    let harness = crate::harness::ScriptedHarness::new(std::sync::Arc::clone(&harness_values));
    let link = crate::harness::ScriptedLink::default();
    let sessions = crate::harness::ScriptedSessionRecord::default();
    let authority = switchboard_approval_custody::RunAuthority {
        enrollment: "enr-1".to_owned(),
        router_run: crate::harness::router_run(3),
    };
    let wait_log = crate::harness::ForcingWaitLog::default();
    let service = std::sync::Arc::new(switchboard_approval_custody::ApprovalCustodyService::new(
        authority.clone(),
        custody_values,
        harness.clone(),
        link.clone(),
        sessions.clone(),
        ClockApprovalIdMint::new(clock.clone()),
        std::sync::Arc::new(wait_log.clone()),
    ));
    wait_log.attach(
        &(std::sync::Arc::clone(&service)
            as std::sync::Arc<dyn switchboard_approval_custody::ApprovalWaitForceCallbacks>),
    );
    let binding = owner_values.allocate_session_binding(request_nonce(1));
    sessions.set("session-alpha", Some(crate::harness::central_session(500)));
    service.register_session_binding(binding.clone(), "session-alpha".to_owned());

    let scope = switchboard_approval_ports::ApprovalScope::from_admitted_turn(
        binding,
        std::num::NonZeroU64::new(1).expect("run 1"),
        crate::harness::turn_id(301),
    );
    let ask = harness_values.admitted_ask(
        scope,
        request_nonce(50_301),
        crate::harness::sample_offer("Wait across outage"),
    );
    let wait_id = ask.waiting_request().clone();

    // Ask arrives while gate is AwaitingDial -> held, zero raises, zero refusals.
    service.admit_ask(ask);
    assert_eq!(service.outstanding_count(), 1);
    assert!(link.raises().is_empty());
    assert_eq!(harness.submission_count(), 0);

    // Advance the rig's own injected clock past Central's 1-hour window -> Mac NEVER times out locally.
    clock.advance(Duration::from_secs(7_200)).expect("advance");
    assert!(
        clock.monotonic_now() >= router_clock::ClockInstant::ZERO.after(Duration::from_secs(7_200))
    );
    assert_eq!(service.outstanding_count(), 1);
    assert_eq!(harness.submission_count(), 0);

    let make_ready = |conn: u64, dial_num: u64| {
        let link_attempt = switchboard_approval_custody::LinkAttempt {
            connection: conn,
            dial: switchboard_approval_custody::DialAttempt::new(dial_num),
        };
        let reg_call = switchboard_approval_custody::CallKey {
            link: link_attempt.clone(),
            attempt: switchboard_approval_custody::CallAttempt::new(dial_num),
        };
        assert!(service.on_run_gate_event(RunGateEvent::DialStarted {
            link: link_attempt.clone(),
        }));
        assert!(service.on_run_gate_event(RunGateEvent::Welcome {
            authority: authority.clone(),
            link: link_attempt.clone(),
        }));
        assert!(
            service.on_run_gate_event(RunGateEvent::PublishRegistration {
                call: reg_call.clone(),
            })
        );
        assert!(service.on_run_gate_event(RunGateEvent::RegistrationReply {
            call: reg_call,
            reply: switchboard_approval_custody::RegisterRunReply::Registered {},
        }));
        link_attempt
    };

    // Gate becomes Ready -> held ask is published on link1.
    let link1 = make_ready(1, 1);
    assert_eq!(link.raises().len(), 1);
    let first = link.raises()[0].clone();
    assert_eq!(first.call.link, link1);

    // No immediate replay. A replacement link supersedes the scheduled retry.
    *link.now.lock().unwrap() = clock.monotonic_now();
    service.on_attempt_settled(
        &wait_id,
        first.call.clone(),
        LinkAttemptDisposition::NotReached,
    );
    assert_eq!(link.raises().len(), 1, "no immediate retry");

    assert_eq!(
        service.next_retry_deadline(),
        Some(clock.monotonic_now().after(Duration::from_secs(5)))
    );
    // Reconnect on link2 -> Raise retries on link2 with a new call number and the exact same body.
    service.on_run_gate_event(RunGateEvent::ConnectionLost { link: link1 });
    let link2 = make_ready(2, 2);
    assert_eq!(link.raises().len(), 2);
    let second = link.raises()[1].clone();
    assert_eq!(second.call.link, link2);
    assert_ne!(second.call.attempt, first.call.attempt);
    assert_eq!(second.request, first.request);

    assert_eq!(service.next_retry_deadline(), None);
    // A lost answer also schedules a retry without a spin.
    service.on_attempt_settled(&wait_id, second.call, LinkAttemptDisposition::AnswerLost);
    assert_eq!(link.raises().len(), 2);

    assert_eq!(
        service.next_retry_deadline(),
        Some(clock.monotonic_now().after(Duration::from_secs(5)))
    );
    // Reconnect on link3 -> retries on link3, receives receipt, and never resends after link4.
    service.on_run_gate_event(RunGateEvent::ConnectionLost { link: link2 });
    let link3 = make_ready(3, 3);
    assert_eq!(link.raises().len(), 3);
    let third = link.raises()[2].clone();
    assert_eq!(third.call.link, link3);
    assert_eq!(third.request, first.request);

    service.on_attempt_settled(
        &wait_id,
        third.call,
        LinkAttemptDisposition::Answered(LinkCallAnswer::Raise(RaiseReply::Receipt {
            receipt: sample_receipt(&third.request),
        })),
    );
    service.on_run_gate_event(RunGateEvent::ConnectionLost { link: link3 });
    let _link4 = make_ready(4, 4);
    service.accepted_renewal(&4);
    assert_eq!(service.next_retry_deadline(), None);
    assert_eq!(
        link.raises().len(),
        3,
        "an acknowledged raise must never be sent again"
    );
}

#[test]
fn pre_authority_awaiting_run_wait_sends_local_refusal_on_replyable_stop_only() {
    let (harness_values, custody_values, owner_values) =
        switchboard_approval_ports::approval_value_builders();
    let harness_values = std::sync::Arc::new(harness_values);
    let harness = crate::harness::ScriptedHarness::new(std::sync::Arc::clone(&harness_values));
    let link = crate::harness::ScriptedLink::default();
    let sessions = crate::harness::ScriptedSessionRecord::default();
    let wait_log = crate::harness::ForcingWaitLog::default();
    let service = std::sync::Arc::new(
        switchboard_approval_custody::ApprovalCustodyService::new_awaiting_authority(
            custody_values,
            harness.clone(),
            link.clone(),
            sessions.clone(),
            crate::harness::SequentialIdMint::starting_at(8_000),
            std::sync::Arc::new(wait_log.clone()),
        ),
    );
    wait_log.attach(
        &(std::sync::Arc::clone(&service)
            as std::sync::Arc<dyn switchboard_approval_custody::ApprovalWaitForceCallbacks>),
    );
    let binding = owner_values.allocate_session_binding(request_nonce(81));
    sessions.set(
        "session-pre-auth",
        Some(crate::harness::central_session(581)),
    );
    service.register_session_binding(binding.clone(), "session-pre-auth".to_owned());

    let make = |n: u64, title: &str| {
        let scope = switchboard_approval_ports::ApprovalScope::from_admitted_turn(
            binding.clone(),
            std::num::NonZeroU64::new(1).expect("run 1"),
            crate::harness::turn_id(n),
        );
        let ask = harness_values.admitted_ask(
            scope,
            request_nonce(n + 80_000),
            crate::harness::sample_offer(title),
        );
        (ask.waiting_request().clone(), ask)
    };

    let (w_turn, ask_turn) = make(1, "Pre-auth turn stop");
    let (w_close, ask_close) = make(2, "Pre-auth session close");
    let (w_withdrawn, ask_withdrawn) = make(3, "Pre-auth withdrawn");
    service.admit_ask(ask_turn);
    service.admit_ask(ask_close);
    service.admit_ask(ask_withdrawn);
    assert_eq!(service.outstanding_count(), 3);
    assert!(link.raises().is_empty());

    service.wait_ended(harness_values.wait_ended(
        w_turn.clone(),
        switchboard_approval_ports::MacWaitCause::TurnStopRequested,
    ));
    let subs = harness.take_submissions();
    assert_eq!(subs.len(), 1);
    assert_eq!(subs[0].waiting_request, w_turn);
    assert_eq!(
        subs[0].reply,
        ReplyKind::LocalRefusal(LocalApprovalRefusal::WaitStopped(
            switchboard_approval_ports::ReplyableStopCause::TurnStopped,
        ))
    );

    service.wait_ended(harness_values.wait_ended(
        w_close.clone(),
        switchboard_approval_ports::MacWaitCause::SessionClosed,
    ));
    let subs = harness.take_submissions();
    assert_eq!(subs.len(), 1);
    assert_eq!(subs[0].waiting_request, w_close);
    assert_eq!(
        subs[0].reply,
        ReplyKind::LocalRefusal(LocalApprovalRefusal::WaitStopped(
            switchboard_approval_ports::ReplyableStopCause::SessionClosed,
        ))
    );

    service.wait_ended(harness_values.wait_ended(
        w_withdrawn.clone(),
        switchboard_approval_ports::MacWaitCause::AgentAskWithdrawn,
    ));
    assert_eq!(harness.submission_count(), 0);
    assert!(
        harness
            .releases
            .lock()
            .expect("lock")
            .contains(&w_withdrawn)
    );
    assert!(link.raises().is_empty());
    assert!(link.stops().is_empty());
    assert_eq!(service.outstanding_count(), 0);
}

#[test]
fn admits_past_256_waits_and_still_reads_legacy_central_too_many_outstanding() {
    const OVER_FORMER_CAP: usize = 257;
    let rig = TestRig::new(4);
    let link1 = rig.make_ready(1);

    // Admit 257 waits: no local cap refuses the 257th ask.
    let mut waits = Vec::with_capacity(OVER_FORMER_CAP);
    for idx in 0..OVER_FORMER_CAP {
        let (wait_id, ask) = rig.make_ask(rig.binding.clone(), &format!("Ask {idx}"));
        rig.service.admit_ask(ask);
        waits.push(wait_id);
    }
    assert_eq!(rig.service.outstanding_count(), OVER_FORMER_CAP);
    assert_eq!(rig.link.raises().len(), OVER_FORMER_CAP);
    assert!(rig.harness.take_submissions().is_empty());

    // An older Central answering TooManyOutstanding on wait 0 still delivers
    // RaiseRefused(TooManyOutstanding) and closes that wait cleanly.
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
    assert_eq!(rig.service.outstanding_count(), OVER_FORMER_CAP - 1);

    // Wait 1 with an earlier AnswerLost retries after five seconds and gets legacy
    // TooManyOutstanding, owing HolderRefusedLocally stop until Central answers the stop.
    let second_raise = rig.link.raises()[1].clone();
    rig.service.on_attempt_settled(
        &waits[1],
        second_raise.call,
        LinkAttemptDisposition::AnswerLost,
    );
    assert_eq!(
        rig.link.raises().len(),
        OVER_FORMER_CAP,
        "AnswerLost does not trigger an immediate retry"
    );
    *rig.link.now.lock().unwrap() = rig.service.next_retry_deadline().unwrap();
    rig.service.pump_due_calls();
    let retry_second = rig.link.raises().last().unwrap().clone();
    assert_eq!(retry_second.call.link, link1);
    assert_eq!(retry_second.request, second_raise.request);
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
    assert_eq!(rig.service.outstanding_count(), OVER_FORMER_CAP - 1);

    // Once Central settles the owed Stop, the wait closes cleanly.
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
    assert_eq!(rig.service.outstanding_count(), OVER_FORMER_CAP - 2);

    // Clean stop on wait 2 verifies LocalStop works while others are held.
    rig.service.wait_ended(
        rig.harness_values
            .wait_ended(waits[2].clone(), MacWaitCause::TurnStopRequested),
    );
    let _ = rig.harness.take_submissions();
}

#[test]
fn new_mac_still_reads_0_1_257_central_too_many_outstanding_wire_frame() {
    let rig = TestRig::new(14);
    rig.make_ready(1);
    let (wait_id, ask) = rig.make_ask(rig.binding.clone(), "Legacy Central wire test");
    rig.service.admit_ask(ask);
    let raise = rig.link.raises()[0].clone();

    // Literal wire JSON emitted by a 0.1.257 Central when its 256 cap was hit.
    let legacy_reply: RaiseReply =
        serde_json::from_str(r#"{"kind":"tooManyOutstanding"}"#).expect("parse legacy wire reply");
    assert_eq!(legacy_reply, RaiseReply::TooManyOutstanding {});

    rig.service.on_attempt_settled(
        &wait_id,
        raise.call,
        LinkAttemptDisposition::Answered(LinkCallAnswer::Raise(legacy_reply)),
    );
    let subs = rig.harness.take_submissions();
    assert_eq!(subs.len(), 1);
    assert_eq!(subs[0].waiting_request, wait_id);
    assert_eq!(
        subs[0].reply,
        ReplyKind::LocalRefusal(LocalApprovalRefusal::RaiseRefused(
            TerminalRaiseRefusal::TooManyOutstanding
        ))
    );
    assert_eq!(rig.service.outstanding_count(), 0);
}

#[path = "approval_retry_test.rs"]
mod approval_retry_test;
