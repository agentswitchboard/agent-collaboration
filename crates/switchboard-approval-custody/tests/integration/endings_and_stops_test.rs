//! V11 rows 4 & 6: DeliverEnding branches, claim-before-received witness, and Mac-first ends.

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

use approval_request_protocol::{
    CancelReason, DeliverEndingReply, HolderStopCause, ProviderStopCause, RaiseReply,
    StopReceiptEnding, StopReply, StopRequest,
};
use switchboard_approval_custody::{
    DialAttempt, LinkAttempt, LinkAttemptDisposition, LinkCallAnswer, LinkDispatch, RunGateEvent,
};
use switchboard_approval_ports::{
    ApprovalCustodyPort as _, LocalApprovalRefusal, MacWaitCause, ProviderAskEnding, ReplyKind,
    ReplyableStopCause,
};

use crate::harness::{TestRig, sample_decision_ending, sample_receipt};

#[test]
fn deliver_ending_covers_all_reply_branches_and_records_claim_before_received() {
    let rig = TestRig::new(10);
    let (wait_id, ask) = rig.make_ask(rig.binding.clone(), "Check endings");
    rig.service.admit_ask(ask);

    // Dialed but not ready -> HolderNotReady.
    let link_not_ready = LinkAttempt {
        connection: 1,
        dial: DialAttempt::new(1),
    };
    assert!(rig.service.on_run_gate_event(RunGateEvent::DialStarted {
        link: link_not_ready.clone(),
    }));
    // Build a synthetic ending against a ready ask first after becoming ready.
    rig.service.on_run_gate_event(RunGateEvent::ConnectionLost {
        link: link_not_ready,
    });
    let link1 = rig.make_ready(2);
    let raise = rig.link.raises()[0].clone();
    rig.service.on_attempt_settled(
        &wait_id,
        raise.call,
        LinkAttemptDisposition::Answered(LinkCallAnswer::Raise(RaiseReply::Receipt {
            receipt: sample_receipt(&raise.request),
        })),
    );

    // Stale connection -> ignored (None).
    let stale_link = LinkAttempt {
        connection: 99,
        dial: DialAttempt::new(99),
    };
    let ending_opt1 = sample_decision_ending(&raise.request, 1);
    assert_eq!(
        rig.service
            .handle_deliver_ending(rig.authority.clone(), stale_link, ending_opt1.clone()),
        None
    );

    // NotReady on current dialing link -> HolderNotReady.
    rig.service
        .on_run_gate_event(RunGateEvent::ConnectionLost { link: link1 });
    let dialing = LinkAttempt {
        connection: 3,
        dial: DialAttempt::new(10),
    };
    assert!(rig.service.on_run_gate_event(RunGateEvent::DialStarted {
        link: dialing.clone(),
    }));
    assert_eq!(
        rig.service.handle_deliver_ending(
            rig.authority.clone(),
            dialing.clone(),
            ending_opt1.clone()
        ),
        Some(DeliverEndingReply::HolderNotReady {})
    );
    rig.service
        .on_run_gate_event(RunGateEvent::ConnectionLost { link: dialing });
    let link2 = rig.make_ready(4);

    // Claim-before-received witness: at the moment Received is returned to the link,
    // the claim MUST already be committed (a conflicting ending sent inside the ack gets EndingDiffers,
    // and duplicate gets Received) and submit_started_reply has NOT been called yet!
    let ending_opt2 = sample_decision_ending(&raise.request, 2);
    let events = Arc::new(Mutex::new(Vec::<&'static str>::new()));
    let saw_conflict_recorded = Arc::new(AtomicBool::new(false));
    let events_ack = Arc::clone(&events);
    let conflict_flag = Arc::clone(&saw_conflict_recorded);

    let reply = rig.service.handle_deliver_ending_with_ack(
        rig.authority.clone(),
        link2.clone(),
        ending_opt1.clone(),
        |ack| {
            assert_eq!(ack, DeliverEndingReply::Received {});
            events_ack.lock().expect("lock").push("received_sent");
            // Submit has NOT yet run while Received is being acknowledged.
            assert_eq!(rig.harness.submission_count(), 0);
            // Duplicate ending while claim is held -> Received, zero extra writes.
            assert_eq!(
                rig.service.handle_deliver_ending(
                    rig.authority.clone(),
                    link2.clone(),
                    ending_opt1.clone(),
                ),
                Some(DeliverEndingReply::Received {})
            );
            // Conflicting ending while claim is held -> EndingDiffers & conflict recorded BEFORE reply.
            assert_eq!(
                rig.service.handle_deliver_ending(
                    rig.authority.clone(),
                    link2.clone(),
                    ending_opt2.clone(),
                ),
                Some(DeliverEndingReply::EndingDiffers {})
            );
            conflict_flag.store(!rig.service.ending_conflicts().is_empty(), Ordering::SeqCst);
        },
    );
    assert_eq!(reply, Some(DeliverEndingReply::Received {}));
    assert!(saw_conflict_recorded.load(Ordering::SeqCst));
    assert_eq!(rig.observer.conflicts.lock().expect("lock").len(), 1);
    assert_eq!(*events.lock().expect("lock"), vec!["received_sent"]);

    // Exactly ONE write occurred for the repeated ending!
    let subs = rig.harness.take_submissions();
    assert_eq!(subs.len(), 1);
    assert_eq!(subs[0].waiting_request, wait_id);
    assert!(matches!(
        subs[0].reply,
        ReplyKind::CentralEnding(ProviderAskEnding::ProviderApproval { .. })
    ));

    // Post-release ending -> NotHeld.
    assert_eq!(
        rig.service
            .handle_deliver_ending(rig.authority.clone(), link2, ending_opt1),
        Some(DeliverEndingReply::NotHeld {})
    );
}

#[test]
fn mac_first_end_in_all_four_positions_and_lost_stop_retried_across_two_reconnects() {
    let rig = TestRig::new(11);

    // Position 1: Never raised (gate not ready) -> local refusal written, Central hears nothing.
    let (w_never, ask_never) = rig.make_ask(rig.binding.clone(), "Never raised");
    rig.service.admit_ask(ask_never);
    rig.service.wait_ended(
        rig.harness_values
            .wait_ended(w_never.clone(), MacWaitCause::TurnStopRequested),
    );
    assert!(rig.link.raises().is_empty());
    assert!(rig.link.stops().is_empty());
    let subs = rig.harness.take_submissions();
    assert_eq!(subs.len(), 1);
    assert_eq!(subs[0].waiting_request, w_never);
    assert_eq!(
        subs[0].reply,
        ReplyKind::LocalRefusal(LocalApprovalRefusal::WaitStopped(
            ReplyableStopCause::TurnStopped
        ))
    );
    assert_eq!(rig.service.active_wait_count(), 0);

    // Position 2: May have been raised, no ending claimed -> Stop owed, retried across 2 reconnects
    // even after agent request is already gone!
    let link1 = rig.make_ready(1);
    let (w_raised, ask_raised) = rig.make_ask(rig.binding.clone(), "May have been raised");
    rig.service.admit_ask(ask_raised);
    let raise_rec = rig.link.raises()[0].clone();
    rig.service.on_attempt_settled(
        &w_raised,
        raise_rec.call,
        LinkAttemptDisposition::Answered(LinkCallAnswer::Raise(RaiseReply::Receipt {
            receipt: sample_receipt(&raise_rec.request),
        })),
    );

    rig.service.wait_ended(
        rig.harness_values
            .wait_ended(w_raised.clone(), MacWaitCause::SessionClosed),
    );
    // Agent gets refusal immediately.
    let subs = rig.harness.take_submissions();
    assert_eq!(subs.len(), 1);
    assert_eq!(
        subs[0].reply,
        ReplyKind::LocalRefusal(LocalApprovalRefusal::WaitStopped(
            ReplyableStopCause::SessionClosed
        ))
    );
    // DeliverEnding while stop is owed -> StopOwed.
    let ending = sample_decision_ending(&raise_rec.request, 1);
    assert_eq!(
        rig.service
            .handle_deliver_ending(rig.authority.clone(), link1.clone(), ending),
        Some(DeliverEndingReply::StopOwed {})
    );
    assert_eq!(rig.link.stops().len(), 1);
    let stop1 = rig.link.stops()[0].clone();
    assert_eq!(stop1.authority, rig.authority);
    assert!(matches!(
        stop1.request,
        StopRequest::Provider {
            cause: ProviderStopCause::SessionClosed,
            ..
        }
    ));

    // Connection 1 drops before stop 1 answers -> reconnect 1 retries with new CallKey and same body/digest!
    rig.service
        .on_run_gate_event(RunGateEvent::ConnectionLost { link: link1 });
    rig.service.on_attempt_settled(
        &w_raised,
        stop1.call.clone(),
        LinkAttemptDisposition::AnswerLost,
    );
    let link2 = rig.make_ready(2);
    assert_eq!(rig.link.stops().len(), 2);
    let stop2 = rig.link.stops()[1].clone();
    assert_eq!(stop2.request, stop1.request);
    assert_ne!(stop2.call, stop1.call);

    // Connection 2 drops before stop 2 answers -> reconnect 2 retries again!
    rig.service
        .on_run_gate_event(RunGateEvent::ConnectionLost { link: link2 });
    rig.service.on_attempt_settled(
        &w_raised,
        stop2.call.clone(),
        LinkAttemptDisposition::AnswerLost,
    );
    let link3 = rig.make_ready(3);
    assert_eq!(rig.link.stops().len(), 3);
    let stop3 = rig.link.stops()[2].clone();
    assert_eq!(stop3.request, stop1.request);
    assert_ne!(stop3.call, stop2.call);

    // Central settles stop 3 -> wait is now completely forgotten.
    rig.service.on_attempt_settled(
        &w_raised,
        stop3.call,
        LinkAttemptDisposition::Answered(LinkCallAnswer::Stop(StopReply::Stands {
            ending: StopReceiptEnding::Cancelled {
                reason: CancelReason::Stopped {
                    cause: HolderStopCause::SessionClosed,
                },
            },
        })),
    );
    assert_eq!(rig.service.outstanding_count(), 0);
    assert_eq!(rig.service.active_wait_count(), 0);

    // Position 3: Ending already claimed, write NOT started -> Mac refusal replaces claimed ending, NO stop owed!
    let (w_claimed, ask_claimed) = rig.make_ask(rig.binding.clone(), "Claimed not started");
    rig.service.admit_ask(ask_claimed);
    let raise_c = rig.link.raises().last().expect("raise").clone();
    rig.service.on_attempt_settled(
        &w_claimed,
        raise_c.call,
        LinkAttemptDisposition::Answered(LinkCallAnswer::Raise(RaiseReply::Receipt {
            receipt: sample_receipt(&raise_c.request),
        })),
    );
    let stops_before = rig.link.stops().len();
    let ending_c = sample_decision_ending(&raise_c.request, 1);
    let reply = rig.service.handle_deliver_ending_with_ack(
        rig.authority.clone(),
        link3.clone(),
        ending_c,
        |ack| {
            assert_eq!(ack, DeliverEndingReply::Received {});
            // Mac stop arrives AFTER claim + Received, BEFORE StartWrite!
            rig.service.wait_ended(
                rig.harness_values
                    .wait_ended(w_claimed.clone(), MacWaitCause::TurnStopRequested),
            );
        },
    );
    assert_eq!(reply, Some(DeliverEndingReply::Received {}));
    assert_eq!(
        rig.link.stops().len(),
        stops_before,
        "no stop is owed once ending was claimed"
    );
    let subs = rig.harness.take_submissions();
    assert_eq!(subs.len(), 1);
    assert_eq!(subs[0].waiting_request, w_claimed);
    assert_eq!(
        subs[0].reply,
        ReplyKind::LocalRefusal(LocalApprovalRefusal::WaitStopped(
            ReplyableStopCause::TurnStopped
        ))
    );

    // Position 4: Write already started/completed -> late stop changes nothing, no second write, no stop!
    let (w_started, ask_started) = rig.make_ask(rig.binding.clone(), "Already started");
    rig.service.admit_ask(ask_started);
    let raise_s = rig.link.raises().last().expect("raise").clone();
    rig.service.on_attempt_settled(
        &w_started,
        raise_s.call,
        LinkAttemptDisposition::Answered(LinkCallAnswer::Raise(RaiseReply::Receipt {
            receipt: sample_receipt(&raise_s.request),
        })),
    );
    let ending_s = sample_decision_ending(&raise_s.request, 1);
    assert_eq!(
        rig.service
            .handle_deliver_ending(rig.authority.clone(), link3, ending_s),
        Some(DeliverEndingReply::Received {})
    );
    assert_eq!(rig.harness.take_submissions().len(), 1);
    rig.service.wait_ended(
        rig.harness_values
            .wait_ended(w_started, MacWaitCause::TurnStopRequested),
    );
    assert_eq!(rig.harness.submission_count(), 0);
    assert_eq!(rig.link.stops().len(), stops_before);
}

#[test]
fn provider_withdrew_agent_connection_lost_and_capability_withdrawn_behave_distinctly() {
    let rig = TestRig::new(12);
    let link = rig.make_ready(1);

    // 1. AgentAskWithdrawn -> ProviderWithdrew: no reply written, unstarted wait released, Stop owed with AskWithdrawn.
    let (w_withdrew, ask_w) = rig.make_ask(rig.binding.clone(), "Withdrawn ask");
    rig.service.admit_ask(ask_w);
    let raise_w = rig.link.raises()[0].clone();
    rig.service.on_attempt_settled(
        &w_withdrew,
        raise_w.call,
        LinkAttemptDisposition::Answered(LinkCallAnswer::Raise(RaiseReply::Receipt {
            receipt: sample_receipt(&raise_w.request),
        })),
    );
    rig.service.wait_ended(
        rig.harness_values
            .wait_ended(w_withdrew.clone(), MacWaitCause::AgentAskWithdrawn),
    );
    assert_eq!(rig.harness.submission_count(), 0);
    assert!(
        rig.harness
            .releases
            .lock()
            .expect("lock")
            .contains(&w_withdrew)
    );
    assert_eq!(rig.link.stops().len(), 1);
    assert!(matches!(
        rig.link.stops()[0].request,
        StopRequest::Provider {
            cause: ProviderStopCause::AskWithdrawn,
            ..
        }
    ));

    // 2. AgentConnectionLost -> LocalStop(ProviderConnectionLost): no reply written, Stop owed with ProviderConnectionLost.
    let (w_conn, ask_c) = rig.make_ask(rig.binding.clone(), "Conn lost ask");
    rig.service.admit_ask(ask_c);
    let raise_c = rig.link.raises()[1].clone();
    rig.service.on_attempt_settled(
        &w_conn,
        raise_c.call,
        LinkAttemptDisposition::Answered(LinkCallAnswer::Raise(RaiseReply::Receipt {
            receipt: sample_receipt(&raise_c.request),
        })),
    );
    rig.service.wait_ended(
        rig.harness_values
            .wait_ended(w_conn.clone(), MacWaitCause::AgentConnectionLost),
    );
    assert_eq!(rig.harness.submission_count(), 0);
    assert!(rig.harness.releases.lock().expect("lock").contains(&w_conn));
    assert_eq!(rig.link.stops().len(), 2);
    assert!(matches!(
        rig.link.stops()[1].request,
        StopRequest::Provider {
            cause: ProviderStopCause::ProviderConnectionLost,
            ..
        }
    ));

    // 3. reply_handle_unavailable on a claimed-but-unstarted wait -> CapabilityWithdrawn:
    // no write, no WriteFinished, no Stop owed.
    let (w_cap, ask_cap) = rig.make_ask(rig.binding.clone(), "Cap withdrawn ask");
    rig.service.admit_ask(ask_cap);
    let raise_cap = rig.link.raises()[2].clone();
    rig.service.on_attempt_settled(
        &w_cap,
        raise_cap.call,
        LinkAttemptDisposition::Answered(LinkCallAnswer::Raise(RaiseReply::Receipt {
            receipt: sample_receipt(&raise_cap.request),
        })),
    );
    let writer_outcomes_before = rig.observer.writer_outcomes.lock().expect("lock").len();
    let stops_before = rig.link.stops().len();
    let ending_cap = sample_decision_ending(&raise_cap.request, 1);
    let reply = rig.service.handle_deliver_ending_with_ack(
        rig.authority.clone(),
        link,
        ending_cap,
        |ack| {
            assert_eq!(ack, DeliverEndingReply::Received {});
            rig.service.reply_handle_unavailable(
                rig.harness_values.reply_handle_unavailable(w_cap.clone()),
            );
        },
    );
    assert_eq!(reply, Some(DeliverEndingReply::Received {}));
    assert_eq!(rig.harness.submission_count(), 0);
    assert_eq!(rig.link.stops().len(), stops_before);
    assert_eq!(
        rig.observer.writer_outcomes.lock().expect("lock").len(),
        writer_outcomes_before
    );
    assert!(rig.harness.releases.lock().expect("lock").contains(&w_cap));
}

#[test]
fn local_stop_while_raise_in_flight_publishes_stop_immediately_when_raise_answer_is_lost() {
    let rig = TestRig::new(13);
    let link = rig.make_ready(1);

    let (waiting_request, ask) = rig.make_ask(rig.binding.clone(), "Stop after lost Raise");
    rig.service.admit_ask(ask);
    assert_eq!(rig.link.raises().len(), 1);
    let raise_call = rig.link.raises()[0].call.clone();
    assert_eq!(raise_call.link, link);

    // LocalStop arrives while the initial Raise is still in flight on the ready link.
    // WaitingRequest holds Stop until the in-flight Raise settles.
    rig.service.wait_ended(
        rig.harness_values
            .wait_ended(waiting_request.clone(), MacWaitCause::TurnStopRequested),
    );
    assert!(
        rig.link.stops().is_empty(),
        "Stop must wait for the in-flight Raise to settle before publishing"
    );

    // The in-flight Raise settles with AnswerLost on the SAME still-ready link.
    // Custody blocks same-link Raise retries, but MUST NOT block the newly owed Stop!
    rig.service.on_attempt_settled(
        &waiting_request,
        raise_call.clone(),
        LinkAttemptDisposition::AnswerLost,
    );

    assert_eq!(
        rig.link.raises().len(),
        1,
        "lost Raise must NOT be retried on the same link"
    );
    let stops = rig.link.stops();
    assert_eq!(
        stops.len(),
        1,
        "owed Stop must publish immediately on the still-ready link after Raise AnswerLost"
    );
    assert_eq!(stops[0].call.link, link);
    assert_ne!(
        stops[0].call.attempt, raise_call.attempt,
        "Stop must carry a fresh CallAttempt number"
    );
    assert!(matches!(
        stops[0].request,
        StopRequest::Provider {
            cause: ProviderStopCause::TurnStopped,
            ..
        }
    ));
}

#[test]
fn lane_full_backpressure_keeps_raise_and_owed_stop_eligible_on_same_ready_link() {
    let rig = TestRig::new(14);
    let link = rig.make_ready(1);

    // Fill 8 in-flight Raise slots on one continuously ready link.
    let mut first_eight = Vec::new();
    for index in 0..8 {
        let (wait_id, ask) = rig.make_ask(rig.binding.clone(), &format!("Slot {index}"));
        rig.service.admit_ask(ask);
        first_eight.push(wait_id);
    }
    assert_eq!(rig.link.raises().len(), 8);

    // Settle wait 0 with a Receipt so wait 0 can later owe a Stop on this same ready link.
    let first_raise = rig.link.raises()[0].clone();
    rig.service.on_attempt_settled(
        &first_eight[0],
        first_raise.call,
        LinkAttemptDisposition::Answered(LinkCallAnswer::Raise(RaiseReply::Receipt {
            receipt: sample_receipt(&first_raise.request),
        })),
    );
    let next_attempt_before_full = rig.service.next_call_attempt();

    // 9th Raise hits DEL-13 LaneFull -> LinkDispatch::CapacityFull (rolled back atomically!).
    *rig.link.next_raise_dispatch.lock().expect("lock") = Some(LinkDispatch::CapacityFull);
    let (ninth_wait, ninth_ask) = rig.make_ask(rig.binding.clone(), "Slot 9 queued");
    rig.service.admit_ask(ninth_ask);
    assert_eq!(
        rig.service.next_call_attempt(),
        next_attempt_before_full,
        "CapacityFull on Raise must roll back next_call_attempt with zero phantom attempts"
    );
    let ninth_attempt_rejected = rig.link.raises()[8].call.clone();
    assert_eq!(ninth_attempt_rejected.link, link);

    // Stop wait 0 while lane is full -> Stop hits CapacityFull (rolled back atomically!).
    *rig.link.next_stop_dispatch.lock().expect("lock") = Some(LinkDispatch::CapacityFull);
    rig.service.wait_ended(
        rig.harness_values
            .wait_ended(first_eight[0].clone(), MacWaitCause::TurnStopRequested),
    );
    assert_eq!(
        rig.service.next_call_attempt(),
        next_attempt_before_full,
        "CapacityFull on owed Stop must roll back next_call_attempt with zero phantom attempts"
    );
    let stop_attempt_rejected = rig.link.stops()[0].call.clone();

    // Repeated capacity-full hits on the same due Stop/Raise must NEVER advance next_call_attempt
    // or append phantom entries to WaitingRequest::published_attempts.
    for _ in 0..10 {
        *rig.link.next_stop_dispatch.lock().expect("lock") = Some(LinkDispatch::CapacityFull);
        *rig.link.next_raise_dispatch.lock().expect("lock") = Some(LinkDispatch::CapacityFull);
        rig.service.pump_due_calls();
        assert_eq!(
            rig.service.next_call_attempt(),
            next_attempt_before_full,
            "repeated CapacityFull must accumulate zero phantom call attempts"
        );
    }
    *rig.link.next_stop_dispatch.lock().expect("lock") = None;
    *rig.link.next_raise_dispatch.lock().expect("lock") = None;

    // Now lane capacity frees up on the SAME continuously ready link -> pump_due_calls() publishes
    // BOTH the owed Stop AND the 9th Raise with exact contiguous CallAttempts without reconnecting!
    rig.service.pump_due_calls();

    assert_eq!(
        rig.service.next_call_attempt(),
        next_attempt_before_full + 2,
        "only the two accepted calls (Stop + 9th Raise) should advance next_call_attempt"
    );
    let raises = rig.link.raises();
    let ninth_raises: Vec<_> = raises
        .iter()
        .filter(|r| r.waiting_request == ninth_wait)
        .collect();
    let accepted_ninth = ninth_raises.last().expect("accepted 9th Raise");
    assert_eq!(accepted_ninth.call.link, link);
    assert_eq!(
        accepted_ninth.call.attempt,
        switchboard_approval_custody::CallAttempt::new(next_attempt_before_full + 1)
    );

    let stops = rig.link.stops();
    let accepted_stop = stops.last().expect("accepted Stop");
    assert_eq!(accepted_stop.call.link, link);
    assert_eq!(accepted_stop.call.attempt, stop_attempt_rejected.attempt);
    assert_eq!(
        accepted_stop.call.attempt,
        switchboard_approval_custody::CallAttempt::new(next_attempt_before_full)
    );
}
