//! Lifecycle regression proofs for T-0166 Change 3:
//! - a request that ends locally (`TurnStopRequested`) while waiting sends zero bytes and passes
//!   its reserved place on;
//! - a run that is fenced (`FenceWaits`) while waiting sends zero bytes and passes its reserved
//!   place on;
//! - a generation ending right after `send_raise` queues a reservation leaks zero places.

use std::{
    sync::{Arc, Mutex, mpsc},
    time::Duration,
};

use approval_request_protocol::{ApprovalRequestId, ProviderHolder, Raise};
use central_link_protocol::CentralCall;
use switchboard_approval_custody::{
    ApprovalCustodyLinkCallbacks as _, ApprovalLinkPort as _, CallAttempt, CallKey, DialAttempt,
    LinkAttempt, LinkAttemptDisposition, LinkDispatch, RunAuthority, RunGateEvent,
};
use switchboard_approval_ports::{ApprovalCustodyPort as _, MacWaitCause};
use workspace_ids::CentralSessionId;

use super::{JoinedHarness, sample_offer, yield_turns};

#[tokio::test]
async fn ended_approval_while_waiting_sends_zero_bytes_and_passes_place_on() {
    let h = JoinedHarness::start().await.expect("harness");
    let mut blockers = h.fill_eight(Duration::from_secs(60)).expect("fill eight");
    let before = h.custody.next_call_attempt();

    let (wait_id, ask) = h
        .make_ask(20, "Ended while waiting for place")
        .expect("ask");
    h.custody.admit_ask(ask);
    yield_turns(32).await;

    let ordinary_10 = h
        .submit_non_approval(20, Duration::from_secs(60))
        .expect("ordinary 10");

    // End the waiting request via LocalStop (`TurnStopRequested`, not agent withdrawal).
    h.custody.wait_ended(
        h.harness_values
            .wait_ended(wait_id, MacWaitCause::TurnStopRequested),
    );
    yield_turns(32).await;

    // Free 1 place: unused reserved place passes immediately to ordinary call #10.
    drop(blockers.remove(0));
    yield_turns(64).await;
    assert_eq!(
        h.custody.next_call_attempt(),
        before,
        "locally ended approval must not consume a call attempt"
    );
    assert_eq!(
        h.central_calls.in_flight_count_for_test(),
        8,
        "unused reserved place must pass immediately to ordinary call behind it"
    );

    blockers.clear();
    let mut saw_ordinary = false;
    while let Some(call) = h
        .central_calls
        .refuse_unknown_call_for_test(&h.attempt, h.clock.clone())
    {
        assert!(
            !matches!(call, CentralCall::Raise(_) | CentralCall::Stop(_)),
            "locally ended approval while waiting must write ZERO bytes to Central"
        );
        if matches!(call, CentralCall::RegisterFleetSession(_)) {
            saw_ordinary = true;
        }
    }
    assert!(saw_ordinary);
    drop(ordinary_10);
    h.shutdown().await;
}

#[tokio::test]
async fn fenced_run_while_waiting_sends_zero_bytes_and_passes_place_on() {
    let h = JoinedHarness::start().await.expect("harness");
    let mut blockers = h.fill_eight(Duration::from_secs(60)).expect("fill eight");
    let before = h.custody.next_call_attempt();

    let (_wait_id, ask) = h
        .make_ask(21, "Fenced run while waiting for place")
        .expect("ask");
    h.custody.admit_ask(ask);
    yield_turns(32).await;

    let ordinary_10 = h
        .submit_non_approval(21, Duration::from_secs(60))
        .expect("ordinary 10");

    // Fence all waits on custody via RunGateEffect::FenceWaits while the link and reservation stay live.
    assert!(
        h.custody
            .on_run_gate_event_callback(RunGateEvent::AuthenticatedEnrollmentEnded {
                enrollment: h.enrollment.clone(),
            })
    );
    yield_turns(32).await;

    // Free 1 place: bridge receives place, custody sends nothing, unused place passes to #10.
    drop(blockers.remove(0));
    yield_turns(64).await;
    assert_eq!(
        h.custody.next_call_attempt(),
        before,
        "fenced approval must not consume a call attempt"
    );
    assert_eq!(
        h.central_calls.in_flight_count_for_test(),
        8,
        "unused reserved place must pass immediately to ordinary call behind it"
    );

    blockers.clear();
    let mut saw_ordinary = false;
    while let Some(call) = h
        .central_calls
        .refuse_unknown_call_for_test(&h.attempt, h.clock.clone())
    {
        assert!(
            !matches!(call, CentralCall::Raise(_) | CentralCall::Stop(_)),
            "fenced approval while waiting must write ZERO bytes to Central"
        );
        if matches!(call, CentralCall::RegisterFleetSession(_)) {
            saw_ordinary = true;
        }
    }
    assert!(saw_ordinary);
    drop(ordinary_10);
    h.shutdown().await;
}

#[tokio::test]
async fn generation_end_during_send_leaves_no_place_taken() {
    let h = JoinedHarness::start().await.expect("harness");
    let blockers = h.fill_eight(Duration::from_secs(60)).expect("fill eight");
    let (wait_id, ask) = h.make_ask(6, "End generation mid-send").expect("ask");
    h.custody.admit_ask(ask);
    yield_turns(32).await;

    let authority = RunAuthority {
        enrollment: h.enrollment.clone(),
        router_run: h.router_run.clone(),
    };
    let live_call = CallKey {
        link: LinkAttempt {
            connection: 1,
            dial: DialAttempt::new(1),
        },
        attempt: CallAttempt::new(99),
    };
    let request_id: ApprovalRequestId = "019f0000-0000-7000-8000-00000000e998".parse().unwrap();
    let session_id: CentralSessionId = "019f0000-0000-7000-8000-00000000e005".parse().unwrap();
    let switchboard_approval_ports::ProviderAskOffer::ProviderApproval { offer, .. } =
        sample_offer("Mid-send raise").unwrap()
    else {
        panic!("expected ProviderApproval offer");
    };
    let raise = Raise::ProviderApproval {
        request_id,
        holder: ProviderHolder {
            session_id,
            router_run: h.router_run.clone(),
        },
        offer,
    };

    // Pause `send_raise` on a worker thread AFTER it has observed `state.current` live and
    // BEFORE it enters `submit_approval_call`, then end the generation right at that moment.
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (proceed_tx, proceed_rx) = mpsc::channel();
    let entered_tx = Mutex::new(Some(entered_tx));
    let proceed_rx = Mutex::new(proceed_rx);
    h.bridge.observe_raises_at_bridge(Arc::new(move |_| {
        if let Some(tx) = entered_tx
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
        {
            let _ = tx.send(());
        }
        let _ = proceed_rx
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .recv();
    }));

    let bridge = h.bridge.clone();
    let central_calls = h.central_calls.clone();
    let send_thread =
        std::thread::spawn(move || bridge.send_raise(wait_id, authority, live_call, raise));

    // Wait until `send_raise` is actively mid-flight, then end the generation before resuming it.
    entered_rx.await.expect("send_raise entered bridge");
    h.shutdown().await;
    let _ = proceed_tx.send(());

    let dispatch = send_thread.join().expect("send_raise thread");
    assert_eq!(
        dispatch,
        LinkDispatch::Immediate(LinkAttemptDisposition::NotReached),
        "send_raise interrupted by generation end must return NotReached without reserving a place"
    );
    drop(blockers);
    assert_eq!(
        central_calls.in_flight_count_for_test(),
        0,
        "ending generation mid-send must drop held/waiting reservations and leak zero places"
    );
}

#[tokio::test]
async fn generation_end_after_send_raise_queues_reservation_leaks_zero_places() {
    let h = JoinedHarness::start().await.expect("harness");
    let blockers = h.fill_eight(Duration::from_secs(60)).expect("fill eight");
    let (wait_id, _ask) = h.make_ask(22, "Queued before end").expect("ask");

    let authority = RunAuthority {
        enrollment: h.enrollment.clone(),
        router_run: h.router_run.clone(),
    };
    let live_call = CallKey {
        link: LinkAttempt {
            connection: 1,
            dial: DialAttempt::new(1),
        },
        attempt: CallAttempt::new(98),
    };
    let request_id: ApprovalRequestId = "019f0000-0000-7000-8000-00000000e997".parse().unwrap();
    let session_id: CentralSessionId = "019f0000-0000-7000-8000-00000000e005".parse().unwrap();
    let switchboard_approval_ports::ProviderAskOffer::ProviderApproval { offer, .. } =
        sample_offer("Queued before end").unwrap()
    else {
        panic!("expected ProviderApproval offer");
    };
    let raise = Raise::ProviderApproval {
        request_id,
        holder: ProviderHolder {
            session_id,
            router_run: h.router_run.clone(),
        },
        offer,
    };

    // `send_raise` wins the lock on a full lane and queues a reservation; generation ends right after.
    assert_eq!(
        h.bridge.send_raise(wait_id, authority, live_call, raise),
        LinkDispatch::CapacityFull
    );
    let central_calls = h.central_calls.clone();
    h.shutdown().await;
    drop(blockers);
    assert_eq!(
        central_calls.in_flight_count_for_test(),
        0,
        "ending generation right after send_raise queues a reservation must leak zero places"
    );
}
