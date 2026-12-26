//! Fixed-seed Hegel model property test for `CentralCallHandle` (`T-0166`):
//! exercises submit, reserve, use/drop reservation, give up, write, flush, failed write,
//! answer, refuse, deadline, link end, reconnect, and enrollment end against a simple model.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use central_link_client::ConnectionAttempt;
use central_link_protocol::{
    CentralCallReply, CorrelationId, LinkCallRefusal, MacWorkCall, MacWorkRpc, TypedCallResult,
    session_lifecycle_rpc::EndFleetSessionRpc,
};
use futures_util::FutureExt;
use hegel::generators as gs;
use router_clock::RuntimeClock;
use serde_json::json;

use super::super::{
    AcceptedCentralCall, CallPhase, PendingPlaceReservation, RegisteredWorkLink, ReservationState,
    ReservedPlace,
};
use super::{
    CALL_CAPACITY, CallEnding, CallNotReached, CallSettlement, CentralCallHandle,
    CentralCallSubmission, LaneEntry, WireWriteFence, connection_attempt, lane_enrollment,
};

fn work_req(seq: u64) -> MacWorkCall {
    EndFleetSessionRpc::work_request(
        serde_json::from_value(json!("019f0000-0000-7000-8000-000000000001")).unwrap(),
        serde_json::from_value(json!({
            "target": {
                "kind": "centralId",
                "sessionId": format!("019f0000-0000-7000-8000-{seq:012x}"),
                "attachmentGeneration": 1
            },
            "cause": {"kind": "givenUp"}
        }))
        .unwrap(),
    )
}

fn ok_reply() -> CentralCallReply {
    serde_json::from_value(json!({
        "call": "endFleetSession",
        "envelope": {
            "target": "019f0000-0000-7000-8000-000000000001",
            "body": {"result": "noSuchSession"}
        }
    }))
    .unwrap()
}

#[derive(Default)]
struct ReachCounts {
    submit: AtomicUsize,
    reserve: AtomicUsize,
    use_reservation: AtomicUsize,
    drop_held_reservation: AtomicUsize,
    drop_waiting_reservation: AtomicUsize,
    give_up: AtomicUsize,
    answer: AtomicUsize,
    refuse: AtomicUsize,
    deadline_in_line_lane_full: AtomicUsize,
    deadline_with_place: AtomicUsize,
    failed_write: AtomicUsize,
    link_ends: AtomicUsize,
    request_retirement: AtomicUsize,
    submit_if_place_free_full: AtomicUsize,
    reconnect: AtomicUsize,
    enrollment_ends: AtomicUsize,
}

impl ReachCounts {
    fn assert_all_reached(&self, seed: u64) {
        let r = |c: &AtomicUsize| c.load(Ordering::Relaxed);
        let pairs = [
            ("submit", r(&self.submit)),
            ("reserve", r(&self.reserve)),
            ("use_reservation", r(&self.use_reservation)),
            ("drop_held_reservation", r(&self.drop_held_reservation)),
            (
                "drop_waiting_reservation",
                r(&self.drop_waiting_reservation),
            ),
            ("give_up", r(&self.give_up)),
            ("answer", r(&self.answer)),
            ("refuse", r(&self.refuse)),
            (
                "deadline_in_line_lane_full",
                r(&self.deadline_in_line_lane_full),
            ),
            ("deadline_with_place", r(&self.deadline_with_place)),
            ("failed_write", r(&self.failed_write)),
            ("link_ends", r(&self.link_ends)),
            ("request_retirement", r(&self.request_retirement)),
            (
                "submit_if_place_free_full",
                r(&self.submit_if_place_free_full),
            ),
            ("reconnect", r(&self.reconnect)),
            ("enrollment_ends", r(&self.enrollment_ends)),
        ];
        let summary = pairs
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join(" ");
        eprintln!("hegel central_call_lane seed={seed:#x} counts: {summary}");
        for (name, count) in pairs {
            assert!(count > 0, "expected reach count {name} > 0");
        }
    }
}

struct TrackedCall {
    seq: u64,
    correlation: CorrelationId,
    receipt: Option<AcceptedCentralCall>,
    was_on_wire: bool,
    settled_count: usize,
}

struct TrackedReservation {
    seq: u64,
    pending: Option<PendingPlaceReservation>,
    held: Option<ReservedPlace>,
}

fn last_seq_mut<'a>(
    last_granted_seq: &'a mut Vec<(ConnectionAttempt, u64)>,
    connection: &ConnectionAttempt,
) -> &'a mut u64 {
    if let Some(pos) = last_granted_seq
        .iter()
        .position(|(conn, _)| conn == connection)
    {
        return &mut last_granted_seq[pos].1;
    }
    last_granted_seq.push((connection.clone(), 0));
    &mut last_granted_seq.last_mut().unwrap().1
}

#[derive(Default)]
struct FifoTracker {
    seq_by_corr: BTreeMap<CorrelationId, u64>,
    seq_by_res: BTreeMap<u64, u64>,
    last_granted_seq: Vec<(ConnectionAttempt, u64)>,
    already_granted_calls: BTreeSet<CorrelationId>,
    already_granted_res: BTreeSet<u64>,
}

fn check_lane_invariants(
    calls: &CentralCallHandle,
    active_attempt: Option<&ConnectionAttempt>,
    close_requested: bool,
    fifo: &mut FifoTracker,
) {
    let guard = calls.0.lock();
    let held = guard.held_place_count();
    assert!(
        held <= CALL_CAPACITY,
        "held places ({held}) exceeded CALL_CAPACITY ({CALL_CAPACITY})"
    );

    if let Some(open_conn) = active_attempt
        && !close_requested
    {
        let waiting = guard
            .entries
            .iter()
            .any(|entry| entry.is_waiting_for(open_conn));
        assert!(
            !(held < CALL_CAPACITY && waiting),
            "free place ({held}/{CALL_CAPACITY}) while someone is waiting in line"
        );
    }

    // Track FIFO order of newly granted places on each connection; a closing link grants none.
    for entry in &guard.entries {
        match entry {
            LaneEntry::Call(c) if c.phase != CallPhase::InLine => {
                if fifo.already_granted_calls.insert(c.key.correlation.clone()) {
                    assert!(
                        !(close_requested && active_attempt == Some(&c.key.connection)),
                        "closing link granted a place to call"
                    );
                    let seq = fifo.seq_by_corr[&c.key.correlation];
                    let prev = last_seq_mut(&mut fifo.last_granted_seq, &c.key.connection);
                    assert!(
                        seq > *prev,
                        "FIFO place order broken for call seq={seq} after prev={prev}"
                    );
                    *prev = seq;
                }
            }
            LaneEntry::Reservation(r) if matches!(r.state, ReservationState::Held) => {
                if fifo.already_granted_res.insert(r.key.id) {
                    assert!(
                        !(close_requested && active_attempt == Some(&r.key.connection)),
                        "closing link granted a place to reservation"
                    );
                    let seq = fifo.seq_by_res[&r.key.id];
                    let prev = last_seq_mut(&mut fifo.last_granted_seq, &r.key.connection);
                    assert!(
                        seq > *prev,
                        "FIFO place order broken for reservation seq={seq} after prev={prev}"
                    );
                    *prev = seq;
                }
            }
            LaneEntry::Call(_) | LaneEntry::Reservation(_) => {}
        }
    }
}

fn harvest_settled_calls(
    tracked: &mut [TrackedCall],
    already_granted_calls: &BTreeSet<CorrelationId>,
    counts: &ReachCounts,
    expect_all_settled: bool,
) {
    for item in tracked.iter_mut() {
        let Some(receipt) = item.receipt.as_mut() else {
            continue;
        };
        if let Some(outcome) = (&mut receipt.reply).now_or_never() {
            let settlement = outcome.expect("settled call must deliver an outcome");
            item.settled_count += 1;
            assert_eq!(item.settled_count, 1, "call must settle exactly once");
            match &settlement {
                CallSettlement::NotReached(reason) => {
                    assert!(
                        !item.was_on_wire,
                        "NotReached({reason:?}) call seq={} was already on the wire",
                        item.seq
                    );
                    if matches!(reason, CallNotReached::LaneFull) {
                        assert!(
                            !already_granted_calls.contains(&item.correlation),
                            "LaneFull settled a call seq={} that already held a place",
                            item.seq
                        );
                        counts
                            .deadline_in_line_lane_full
                            .fetch_add(1, Ordering::Relaxed);
                    } else if matches!(reason, CallNotReached::Ended(CallEnding::Deadline)) {
                        counts.deadline_with_place.fetch_add(1, Ordering::Relaxed);
                    }
                }
                CallSettlement::AnswerLost(CallEnding::Deadline) => {
                    counts.deadline_with_place.fetch_add(1, Ordering::Relaxed);
                }
                CallSettlement::Answered(_) => {
                    counts.answer.fetch_add(1, Ordering::Relaxed);
                }
                CallSettlement::RefusedByCentral(_) => {
                    counts.refuse.fetch_add(1, Ordering::Relaxed);
                }
                CallSettlement::AnswerLost(_) => {}
            }
            // Drop receipt after receiving outcome so Drop cancels nothing already settled.
            item.receipt = None;
        } else if expect_all_settled {
            panic!("call seq={} never settled before teardown", item.seq);
        }
    }
}

fn harvest_ready_reservations(reservations: &mut [TrackedReservation]) {
    for res in reservations.iter_mut() {
        let Some(pending) = res.pending.as_mut() else {
            continue;
        };
        match pending.ready.try_recv() {
            Ok(place) => {
                res.held = Some(place);
                res.pending = None;
            }
            Err(tokio::sync::oneshot::error::TryRecvError::Closed) => {
                res.pending = None;
            }
            Err(tokio::sync::oneshot::error::TryRecvError::Empty) => {}
        }
    }
}

#[test]
fn generated_call_lane_histories_preserve_capacity_fifo_and_exact_settlement() {
    const SEED: u64 = 0x0166_2026;
    let counts = Arc::new(ReachCounts::default());
    let counts_ref = counts.clone();

    hegel::Hegel::new(move |case| {
        let steps = case.draw(gs::integers::<usize>().min_value(55).max_value(90));
        let ops: Vec<(u8, u8)> = (0..steps)
            .map(|_| {
                (
                    case.draw(gs::integers::<u8>().min_value(0).max_value(26)),
                    case.draw(gs::integers::<u8>().min_value(0).max_value(15)),
                )
            })
            .collect();

        let (clock, enrollment) = lane_enrollment();
        let calls = CentralCallHandle::default();
        calls.attach_clock(clock.clone());
        let mut attempt = connection_attempt(&clock, &enrollment);
        calls.registered(attempt.clone(), Some(enrollment.clone()));
        let mut active_link: Option<RegisteredWorkLink> = calls.registered_work_link().ok();
        let mut active_attempt: Option<ConnectionAttempt> = Some(attempt.clone());
        let mut close_requested = false;
        let mut enrollment_ended = false;

        let mut next_seq: u64 = 1;
        let mut fifo = FifoTracker::default();

        let mut tracked: Vec<TrackedCall> = Vec::new();
        let mut reservations: Vec<TrackedReservation> = Vec::new();

        for (op, arg) in ops {
            let now = clock.monotonic_now();
            match op {
                // 0..=8: Submit (weighted high so the lane saturates past 8 and builds InLine queues)
                0..=8 => {
                    let ttl_secs = u64::from((arg % 5) + 1);
                    let deadline = now.after(Duration::from_secs(ttl_secs));
                    let seq = next_seq;
                    next_seq += 1;
                    if let CentralCallSubmission::Accepted(receipt) =
                        calls.submit(work_req(seq), deadline)
                    {
                        counts_ref.submit.fetch_add(1, Ordering::Relaxed);
                        let corr = receipt.key.correlation.clone();
                        fifo.seq_by_corr.insert(corr.clone(), seq);
                        tracked.push(TrackedCall {
                            seq,
                            correlation: corr,
                            receipt: Some(receipt),
                            was_on_wire: false,
                            settled_count: 0,
                        });
                    }
                }
                // 9..=11: Reserve place
                9..=11 => {
                    if let Some(link) = &active_link
                        && let Ok(pending) = calls.reserve_place(link)
                    {
                        counts_ref.reserve.fetch_add(1, Ordering::Relaxed);
                        let seq = next_seq;
                        next_seq += 1;
                        fifo.seq_by_res.insert(pending.key.id, seq);
                        reservations.push(TrackedReservation {
                            seq,
                            pending: Some(pending),
                            held: None,
                        });
                    }
                }
                // 12..=13: Use a held reservation (submit_with_place)
                12..=13 => {
                    harvest_ready_reservations(&mut reservations);
                    if let Some(pos) = reservations.iter().position(|r| r.held.is_some()) {
                        let place = reservations[pos].held.take().unwrap();
                        let res_seq = reservations[pos].seq;
                        if let Some(link) = &active_link {
                            let deadline = now.after(Duration::from_secs(5));
                            if let CentralCallSubmission::Accepted(receipt) =
                                calls.submit_with_place(place, link, work_req(res_seq), deadline)
                            {
                                counts_ref.use_reservation.fetch_add(1, Ordering::Relaxed);
                                let corr = receipt.key.correlation.clone();
                                // Takes the reservation's already-granted place in FIFO order.
                                fifo.seq_by_corr.insert(corr.clone(), res_seq);
                                fifo.already_granted_calls.insert(corr.clone());
                                tracked.push(TrackedCall {
                                    seq: res_seq,
                                    correlation: corr,
                                    receipt: Some(receipt),
                                    was_on_wire: false,
                                    settled_count: 0,
                                });
                            }
                        } else {
                            drop(place);
                        }
                    }
                }
                // 14..=15: Drop a waiting or held reservation
                14..=15 => {
                    harvest_ready_reservations(&mut reservations);
                    for drop_waiting in [op == 15, op != 15] {
                        if drop_waiting {
                            if let Some(r) = reservations.iter_mut().find(|r| r.pending.is_some()) {
                                drop(r.pending.take());
                                counts_ref
                                    .drop_waiting_reservation
                                    .fetch_add(1, Ordering::Relaxed);
                                break;
                            }
                        } else if let Some(r) = reservations.iter_mut().find(|r| r.held.is_some()) {
                            drop(r.held.take());
                            counts_ref
                                .drop_held_reservation
                                .fetch_add(1, Ordering::Relaxed);
                            break;
                        }
                    }
                }
                // 16..=18: Begin write + flush or fail before flush
                16..=18 => {
                    if let Some(conn) = &active_attempt {
                        let fence = WireWriteFence::new(clock.clone());
                        if let Some(write) = calls.begin_write(conn, now, &fence) {
                            let corr = write.correlation().clone();
                            if op == 18 && arg % 2 == 0 {
                                write.ended(CallEnding::InvalidFrame);
                                counts_ref.failed_write.fetch_add(1, Ordering::Relaxed);
                            } else {
                                if let Some(item) =
                                    tracked.iter_mut().find(|t| t.correlation == corr)
                                {
                                    item.was_on_wire = true;
                                }
                                write.flushed();
                            }
                        }
                    }
                }
                // 19..=20: Answer (19) or refuse (20) a Written call
                19 | 20 => {
                    let written: Option<(ConnectionAttempt, CorrelationId)> = {
                        let guard = calls.0.lock();
                        guard.entries.iter().find_map(|e| match e {
                            LaneEntry::Call(c) if c.phase == CallPhase::Written => {
                                Some((c.key.connection.clone(), c.key.correlation.clone()))
                            }
                            LaneEntry::Call(_) | LaneEntry::Reservation(_) => None,
                        })
                    };
                    if let Some((conn, corr)) = written {
                        let result = if op == 19 {
                            TypedCallResult::Answered { reply: ok_reply() }
                        } else {
                            TypedCallResult::Refused {
                                reason: LinkCallRefusal::WrongTarget,
                            }
                        };
                        calls.answer(&conn, &corr, result, now);
                    }
                }
                // 21: Caller gives up on a live call
                21 => {
                    let live_indices: Vec<usize> = tracked
                        .iter()
                        .enumerate()
                        .filter_map(|(i, t)| t.receipt.is_some().then_some(i))
                        .collect();
                    if !live_indices.is_empty() {
                        let pick = live_indices[usize::from(arg) % live_indices.len()];
                        if let Some(receipt) = tracked[pick].receipt.take() {
                            tracked[pick].settled_count += 1;
                            drop(receipt);
                            counts_ref.give_up.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                }
                // 22: Advance clock and run expire
                22 => {
                    clock
                        .advance(Duration::from_secs(u64::from((arg % 4) + 1)))
                        .unwrap();
                    calls.0.lock().expire(clock.monotonic_now(), &calls.0);
                }
                // 23: Link ends and reconnects
                23 => {
                    if let Some(conn) = active_attempt.take() {
                        calls.retire(&conn, CallEnding::TransportLost);
                        active_link = None;
                        close_requested = false;
                        counts_ref.link_ends.fetch_add(1, Ordering::Relaxed);
                    } else if !enrollment_ended {
                        attempt = connection_attempt(&clock, &enrollment);
                        calls.registered(attempt.clone(), Some(enrollment.clone()));
                        active_link = calls.registered_work_link().ok();
                        active_attempt = Some(attempt.clone());
                        close_requested = false;
                        counts_ref.reconnect.fetch_add(1, Ordering::Relaxed);
                    }
                }
                // 24: Enrollment ends or new binding
                24 => {
                    if !enrollment_ended {
                        if let Some(conn) = active_attempt.take() {
                            calls.retire(
                                &conn,
                                CallEnding::EnrollmentEnded(
                                    central_link_client::EnrollmentEnd::Revoked,
                                ),
                            );
                            active_link = None;
                            close_requested = false;
                        } else {
                            calls.enrollment_ended();
                        }
                        enrollment_ended = true;
                        counts_ref.enrollment_ends.fetch_add(1, Ordering::Relaxed);
                    } else {
                        calls.new_binding();
                        enrollment_ended = false;
                        attempt = connection_attempt(&clock, &enrollment);
                        calls.registered(attempt.clone(), Some(enrollment.clone()));
                        active_link = calls.registered_work_link().ok();
                        active_attempt = Some(attempt.clone());
                        close_requested = false;
                        counts_ref.reconnect.fetch_add(1, Ordering::Relaxed);
                    }
                }
                // 25: Mark open link as about to close (request_retirement)
                25 => {
                    if let Some(link) = &active_link
                        && !close_requested
                    {
                        calls.request_retirement(link);
                        close_requested = true;
                        counts_ref
                            .request_retirement
                            .fetch_add(1, Ordering::Relaxed);
                    }
                }
                // 26: Approval non-queuing probe (submit_if_place_free)
                _ => {
                    if let Some(link) = &active_link {
                        let seq = next_seq;
                        next_seq += 1;
                        let deadline = now.after(Duration::from_secs(5));
                        match calls.submit_if_place_free(link, work_req(seq), deadline) {
                            CentralCallSubmission::Accepted(receipt) => {
                                let corr = receipt.key.correlation.clone();
                                fifo.seq_by_corr.insert(corr.clone(), seq);
                                tracked.push(TrackedCall {
                                    seq,
                                    correlation: corr,
                                    receipt: Some(receipt),
                                    was_on_wire: false,
                                    settled_count: 0,
                                });
                            }
                            CentralCallSubmission::NotReached(CallNotReached::LaneFull) => {
                                counts_ref
                                    .submit_if_place_free_full
                                    .fetch_add(1, Ordering::Relaxed);
                            }
                            CentralCallSubmission::NotReached(_)
                            | CentralCallSubmission::RefusedByLink(_) => {}
                        }
                    }
                }
            }

            harvest_ready_reservations(&mut reservations);
            harvest_settled_calls(
                &mut tracked,
                &fifo.already_granted_calls,
                &counts_ref,
                false,
            );
            check_lane_invariants(&calls, active_attempt.as_ref(), close_requested, &mut fifo);
        }

        // Teardown: retire active connection, drop reservations, verify every call settled once.
        if let Some(conn) = active_attempt.take() {
            calls.retire(&conn, CallEnding::Shutdown);
        }
        reservations.clear();
        harvest_settled_calls(&mut tracked, &fifo.already_granted_calls, &counts_ref, true);
        assert_eq!(calls.0.lock().held_place_count(), 0);
        assert!(calls.0.lock().entries.is_empty());
    })
    .settings(hegel::Settings::new().test_cases(64).seed(Some(SEED)))
    .run();

    counts.assert_all_reached(SEED);
}
