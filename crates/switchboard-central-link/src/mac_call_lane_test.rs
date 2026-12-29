use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    task::{Context, Wake, Waker},
    time::Duration,
};

use central_link_client::{
    AdmittedConnection, ClientAction, LinkClient, MacCallAnswerError, MacCallResponse,
    PendingRunRegistration, RegisteredConnection, RunRegistrationDecision, WelcomeClockAnchor,
};
use central_link_protocol::{
    CentralCall, CentralCallReply, CorrelationId, DataFrame, HandledMacCalls, LinkCallRefusal,
    LinkFrame, MacCall, MacCallKind, MacCallReply, TypedCallResult,
    approval_rpc::{
        ApprovalHolderTarget, ApprovalServiceTarget, DeliverEndingReply, DeliverEndingRequest,
        RegisterRunReply,
    },
};
use router_clock::{ClockInstant, ManualClock, RuntimeClock};
use serde_json::json;
use workspace_ids::{MachineId, RouterRunId};

use super::{MacCallArrival, MacCallHandle, MacCallIntake, MacCallTable};
use crate::mac_call_policy::{MAX_OPEN_MAC_CALLS, MAX_SEEN_MAC_CALLS};

pub(super) fn correlation(index: usize) -> CorrelationId {
    format!("01934a50-1000-7000-8000-{index:012x}")
        .parse()
        .unwrap()
}

pub(super) fn registered_connection(
    run_suffix: u32,
) -> (RegisteredConnection, MachineId, RouterRunId) {
    let clock = Arc::new(ManualClock::new("2030-01-01T00:00:00Z".parse().unwrap()));
    let machine: MachineId = "01934a50-1000-7000-8000-000000000002".parse().unwrap();
    let run: RouterRunId = format!("01934a50-1000-7000-8000-{run_suffix:012x}")
        .parse()
        .unwrap();
    let mut client = LinkClient::new(machine.clone(), clock.clone());
    let Some(ClientAction::Connect { attempt }) = client.poll_time() else {
        panic!("new client must start with a connect attempt");
    };
    let admitted = AdmittedConnection {
        connection: attempt.clone(),
        clock_anchor: WelcomeClockAnchor {
            central_time: clock.utc_now(),
            observed_at: ClockInstant::ZERO,
        },
    };
    let org: ApprovalServiceTarget =
        serde_json::from_value(json!({"organizationId": "01934a50-1000-7000-8000-000000000001"}))
            .unwrap();
    let reg_corr = correlation(999_999);
    let request_body = serde_json::from_value(json!({"routerRun": run.as_str()})).unwrap();
    let frame = LinkFrame::Data(DataFrame::CallCentral {
        correlation_id: reg_corr.clone(),
        request: Box::new(CentralCall::register_run(org.clone(), request_body)),
    });
    let mut pending = PendingRunRegistration::from_sent_frame(
        admitted,
        &frame,
        clock.monotonic_now().after(Duration::from_secs(5)),
    )
    .unwrap();
    let reply: CentralCallReply = serde_json::from_value(json!({
        "call": "registerRun",
        "envelope": {
            "target": org,
            "body": RegisterRunReply::Registered {}
        }
    }))
    .unwrap();
    let RunRegistrationDecision::Registered(evidence) = pending.observe_reply(
        &attempt,
        &reg_corr,
        &TypedCallResult::Answered { reply },
        clock.monotonic_now(),
    ) else {
        panic!("matching registerRun reply must register");
    };
    (
        RegisteredConnection::from_registration(evidence),
        machine,
        run,
    )
}

pub(super) fn ending_target(machine: &MachineId, run: &RouterRunId) -> ApprovalHolderTarget {
    serde_json::from_value(json!({
        "organizationId": "01934a50-1000-7000-8000-000000000001",
        "machineId": machine,
        "enrollmentId": "01934a50-1000-7000-8000-000000000003",
        "routerRun": run
    }))
    .unwrap()
}

pub(super) fn ending_call(target: ApprovalHolderTarget) -> Box<MacCall> {
    let body: DeliverEndingRequest = serde_json::from_value(json!({
        "requestId": "01934a50-1000-7000-8000-000000000010",
        "contentsDigest": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        "ending": {"kind": "providerApproval", "ending": {"kind": "timedOut"}}
    }))
    .unwrap();
    Box::new(
        serde_json::from_value(json!({
            "call": "deliverEnding",
            "envelope": { "target": target, "body": body }
        }))
        .unwrap(),
    )
}

fn handled_endings() -> HandledMacCalls {
    HandledMacCalls::try_from(vec![MacCallKind::DeliverEnding]).unwrap()
}

struct CountingWaker(AtomicUsize);

impl Wake for CountingWaker {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

#[test]
fn duplicate_correlations_are_ignored_across_handed_over_written_refused_and_unknown() {
    let (registered, machine, run) = registered_connection(4);
    let target = ending_target(&machine, &run);
    let intake = Arc::new(MacCallIntake::default());
    intake.open(registered.admitted().connection.clone());
    let handled = handled_endings();
    let mut table = MacCallTable::default();

    // 1. Handed over -> duplicate ignored (both known and unknown name)
    let id1 = correlation(1);
    assert_eq!(
        table.admit_call(
            id1.clone(),
            registered.clone(),
            ending_call(target.clone()),
            &handled,
            &machine,
            &intake,
        ),
        MacCallArrival::HandedOver
    );
    assert_eq!(
        table.admit_call(
            id1.clone(),
            registered.clone(),
            ending_call(target.clone()),
            &handled,
            &machine,
            &intake,
        ),
        MacCallArrival::Duplicate
    );
    assert_eq!(
        table.admit_unknown_call(id1.clone()),
        MacCallArrival::Duplicate
    );

    // Complete and flush id1 -> duplicate still ignored
    let call1 = intake.try_next_call().unwrap();
    call1
        .answer
        .answer(MacCallReply::deliver_ending(
            target.clone(),
            DeliverEndingReply::Received {},
        ))
        .unwrap();
    assert!(!table.try_poll_dropped());
    let (written_id, _) = table.begin_write().unwrap();
    assert_eq!(written_id, id1);
    table.write_flushed(&id1);
    assert_eq!(
        table.admit_call(
            id1.clone(),
            registered.clone(),
            ending_call(target.clone()),
            &handled,
            &machine,
            &intake,
        ),
        MacCallArrival::Duplicate
    );

    // 2. Link refusal -> duplicate ignored even under unknown name
    let id2 = correlation(2);
    assert_eq!(
        table.admit_unknown_call(id2.clone()),
        MacCallArrival::Refuse(LinkCallRefusal::UnknownCall)
    );
    assert_eq!(
        table.admit_call(
            id2.clone(),
            registered,
            ending_call(target),
            &handled,
            &machine,
            &intake,
        ),
        MacCallArrival::Duplicate
    );
    assert_eq!(table.admit_unknown_call(id2), MacCallArrival::Duplicate);
    assert!(intake.try_next_call().is_none());
}

#[test]
fn open_limit_is_64_and_settled_history_rolls_at_4096() {
    let (registered, machine, run) = registered_connection(5);
    let target = ending_target(&machine, &run);
    let intake = Arc::new(MacCallIntake::default());
    intake.open(registered.admitted().connection.clone());
    let handled = handled_endings();

    // 64 open handed-over calls succeed; 65th closes connection
    let mut table = MacCallTable::default();
    for index in 0..MAX_OPEN_MAC_CALLS {
        assert_eq!(
            table.admit_call(
                correlation(index),
                registered.clone(),
                ending_call(target.clone()),
                &handled,
                &machine,
                &intake,
            ),
            MacCallArrival::HandedOver
        );
    }
    assert_eq!(
        table.admit_call(
            correlation(MAX_OPEN_MAC_CALLS),
            registered,
            ending_call(target),
            &handled,
            &machine,
            &intake,
        ),
        MacCallArrival::CloseConnection
    );

    let mut seen_table = MacCallTable::default();
    for index in 0..MAX_SEEN_MAC_CALLS {
        assert_eq!(
            seen_table.admit_unknown_call(correlation(index)),
            MacCallArrival::Refuse(LinkCallRefusal::UnknownCall)
        );
    }
    // Duplicate of an already-seen correlation still returns Duplicate before the cap check (Row 2 before Row 3)
    assert_eq!(
        seen_table.admit_unknown_call(correlation(0)),
        MacCallArrival::Duplicate
    );
    assert_eq!(
        seen_table.admit_unknown_call(correlation(MAX_SEEN_MAC_CALLS)),
        MacCallArrival::Refuse(LinkCallRefusal::UnknownCall)
    );
    assert_eq!(
        seen_table.admit_unknown_call(correlation(1)),
        MacCallArrival::Duplicate
    );
    assert_eq!(
        seen_table.admit_unknown_call(correlation(0)),
        MacCallArrival::Refuse(LinkCallRefusal::UnknownCall)
    );
}

#[test]
fn ready_answers_do_not_spin_and_dropped_answer_is_seen_immediately() {
    let (registered, machine, run) = registered_connection(6);
    let target = ending_target(&machine, &run);
    let intake = Arc::new(MacCallIntake::default());
    intake.open(registered.admitted().connection.clone());
    let handled = handled_endings();
    let mut table = MacCallTable::default();

    let id1 = correlation(1);
    let id2 = correlation(2);
    assert_eq!(
        table.admit_call(
            id1.clone(),
            registered.clone(),
            ending_call(target.clone()),
            &handled,
            &machine,
            &intake,
        ),
        MacCallArrival::HandedOver
    );
    assert_eq!(
        table.admit_call(
            id2,
            registered,
            ending_call(target.clone()),
            &handled,
            &machine,
            &intake,
        ),
        MacCallArrival::HandedOver
    );

    let call1 = intake.try_next_call().unwrap();
    let call2 = intake.try_next_call().unwrap();

    let wakes = Arc::new(CountingWaker(AtomicUsize::new(0)));
    let waker = Waker::from(wakes.clone());
    let mut cx = Context::from_waker(&waker);

    table.poll_receivers(&mut cx);
    assert!(!table.has_ready_answer());
    assert!(!table.has_dropped());
    assert_eq!(wakes.0.load(Ordering::Relaxed), 0);

    // Handler 1 answers -> wakes once; polling moves it to ready_answers and does not spin
    call1
        .answer
        .answer(MacCallReply::deliver_ending(
            target,
            DeliverEndingReply::Received {},
        ))
        .unwrap();
    assert_eq!(wakes.0.load(Ordering::Relaxed), 1);
    table.poll_receivers(&mut cx);
    assert!(table.has_ready_answer());
    assert!(!table.has_dropped());
    // Polling again while write window is closed triggers zero additional wakes
    table.poll_receivers(&mut cx);
    assert_eq!(wakes.0.load(Ordering::Relaxed), 1);

    // Handler 2 drops while call1's answer is still sitting in ready_answers -> wakes immediately
    drop(call2.answer);
    assert_eq!(wakes.0.load(Ordering::Relaxed), 2);
    table.poll_receivers(&mut cx);
    assert!(table.has_dropped());

    let (taken_id, response) = table.begin_write().unwrap();
    assert_eq!(taken_id, id1);
    assert!(matches!(response, MacCallResponse::Answered(_)));
}

#[test]
fn closing_connection_discards_untaken_calls_and_rejects_late_answers() {
    let (registered, machine, run) = registered_connection(7);
    let target = ending_target(&machine, &run);
    let intake = Arc::new(MacCallIntake::default());
    let handle = MacCallHandle::new(handled_endings(), intake.clone());
    intake.open(registered.admitted().connection.clone());
    let mut table = MacCallTable::default();

    assert_eq!(
        table.admit_call(
            correlation(1),
            registered.clone(),
            ending_call(target.clone()),
            handle.handled_calls(),
            &machine,
            &intake,
        ),
        MacCallArrival::HandedOver
    );
    assert_eq!(
        table.admit_call(
            correlation(2),
            registered.clone(),
            ending_call(target.clone()),
            handle.handled_calls(),
            &machine,
            &intake,
        ),
        MacCallArrival::HandedOver
    );

    let taken = handle.try_next_call().unwrap();
    // Connection ends: intake discards untaken call 2 and table is dropped
    intake.close_connection(&registered.admitted().connection);
    drop(table);

    assert!(handle.try_next_call().is_none());
    assert!(!taken.answer.is_connection_open());
    assert_eq!(
        taken.answer.answer(MacCallReply::deliver_ending(
            target,
            DeliverEndingReply::Received {},
        )),
        Err(MacCallAnswerError::ConnectionClosed)
    );
}

#[tokio::test]
async fn close_permanently_wakes_parked_and_newly_enabled_next_call_waiters() {
    use std::{future::Future, task::Poll};

    // Case 1: parked task awaiting next_call() wakes and returns None on close_permanently()
    let intake = Arc::new(MacCallIntake::default());
    let handle = MacCallHandle::new(handled_endings(), intake.clone());
    let waiter = tokio::spawn({
        let handle = handle.clone();
        async move { handle.next_call().await }
    });
    tokio::task::yield_now().await;
    intake.close_permanently();
    assert!(waiter.await.unwrap().is_none());

    // Case 2: polled once into the pending state, then closed before the next poll
    let intake2 = Arc::new(MacCallIntake::default());
    let handle2 = MacCallHandle::new(handled_endings(), intake2.clone());
    let wakes = Arc::new(CountingWaker(AtomicUsize::new(0)));
    let waker = Waker::from(wakes.clone());
    let mut cx = Context::from_waker(&waker);
    let mut next = Box::pin(handle2.next_call());
    assert!(matches!(next.as_mut().poll(&mut cx), Poll::Pending));
    assert_eq!(wakes.0.load(Ordering::Relaxed), 0);

    intake2.close_permanently();
    assert_eq!(wakes.0.load(Ordering::Relaxed), 1);
    assert!(matches!(next.as_mut().poll(&mut cx), Poll::Ready(None)));

    // Case 3: already permanently closed before next_call() is polled
    let mut already_closed = Box::pin(handle2.next_call());
    assert!(matches!(
        already_closed.as_mut().poll(&mut cx),
        Poll::Ready(None)
    ));
}
#[test]
fn recycling_refusals_preserves_handed_over_and_writing_calls() {
    hegel::Hegel::new(|case: hegel::TestCase| {
        let total = case.draw(
            hegel::generators::integers::<usize>()
                .min_value(9200)
                .max_value(9400),
        );
        let (registered, machine, run) = registered_connection(11);
        let intake = MacCallIntake::default();
        intake.open(registered.admitted().connection.clone());
        let mut table = MacCallTable::default();
        for id in [0, 1] {
            assert_eq!(
                table.admit_call(
                    correlation(id),
                    registered.clone(),
                    ending_call(ending_target(&machine, &run)),
                    &handled_endings(),
                    &machine,
                    &intake
                ),
                MacCallArrival::HandedOver
            );
        }
        intake
            .try_next_call()
            .unwrap()
            .answer
            .refuse(LinkCallRefusal::UnknownCall)
            .unwrap();
        assert!(!table.try_poll_dropped());
        let (writing, _) = table.begin_write().unwrap();
        for index in 2..total {
            assert_eq!(
                table.admit_unknown_call(correlation(index)),
                MacCallArrival::Refuse(LinkCallRefusal::UnknownCall)
            );
        }
        for id in [0, 1, total - 4094, total - 1] {
            assert_eq!(
                table.admit_unknown_call(correlation(id)),
                MacCallArrival::Duplicate
            );
        }
        assert_eq!(table.seen.len(), 4096);
        assert_eq!(table.settled_order.len(), 4094);
        assert_eq!(
            table.admit_unknown_call(correlation(total - 4095)),
            MacCallArrival::Refuse(LinkCallRefusal::UnknownCall)
        );
        table.write_flushed(&writing);
        for index in total..total + 4095 {
            assert_eq!(
                table.admit_unknown_call(correlation(index)),
                MacCallArrival::Refuse(LinkCallRefusal::UnknownCall)
            );
        }
        assert_eq!(
            table.admit_unknown_call(writing),
            MacCallArrival::Refuse(LinkCallRefusal::UnknownCall)
        );
        drop(intake.try_next_call().unwrap());
        assert!(table.try_poll_dropped());
    })
    .settings(hegel::Settings::new().test_cases(8).seed(Some(0x4096)))
    .run();
}
