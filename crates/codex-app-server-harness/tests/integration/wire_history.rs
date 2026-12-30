//! Model one live turn using input receipts and server-side observations, independently
//! of the run ledger, the state tables and the implementation's deduplication keys.
use super::{
    fixture::receipt,
    wire_fixture::*,
    wire_paging::{Cap, recover_newest_turn},
};
use hegel::generators as gs;
use serde_json::json;
use std::time::Duration;
use switchboard_harness_contracts::{
    ActivationSetup, AuthorizationTarget, CancelDrainStart, CancelDrainWait, DispatchResult,
    LifecycleFact, ObservedRunActivity, OpeningFact, ReplyAdmission, StopReason, WireOutcome,
    WorkReply,
};

#[derive(Clone, Copy, Debug)]
enum Action {
    Request,
    Reconnect,
    Resolve,
    Answer,
    SteerAccepted,
    SteerRefused,
    Stop,
}
#[derive(Default)]
struct Model {
    outstanding: Option<i64>,
    asks: i64,
    resolved: usize,
    answered: usize,
    refused: usize,
    accepted: usize,
    stopped: bool,
}
impl Model {
    fn step(&mut self, event: Action) {
        match event {
            Action::Request if self.outstanding.is_none() => {
                self.asks += 1;
                self.outstanding = Some(self.asks)
            }
            Action::Resolve if self.outstanding.take().is_some() => self.resolved += 1,
            Action::Answer if self.outstanding.take().is_some() => self.answered += 1,
            Action::SteerRefused => self.refused += 1,
            Action::SteerAccepted => self.accepted += 1,
            Action::Stop => {
                self.stopped = true;
                if self.outstanding.take().is_some() {
                    self.resolved += 1
                }
            }
            _ => {}
        }
    }
}

#[test]
fn drawn_wire_history() {
    let mut required = Coverage::default();
    let mut varied = ActionCounts::default();
    hegel::Hegel::new(|case| run_history(&case, &mut required, &mut varied))
        .settings(hegel::Settings::new().test_cases(300))
        .run();
    eprintln!("Wire required {required:?}, drawn actions {varied:?}");
    assert!(
        required.long_threads > 0
            && required.slow_receivers > 0
            && required.late_decisions > 0
            && required.late_leases > 0
    );
    assert!(
        varied.histories > 0
            && varied.requests > 0
            && varied.answers > 0
            && varied.closed_without_answer > 0
            && varied.refused_steers > 0
            && varied.accepted_steers > 0
            && varied.reconnects > 0
            && varied.stops > 0
    );
}

#[derive(Debug, Default)]
struct ActionCounts {
    histories: usize,
    requests: i64,
    answers: usize,
    closed_without_answer: usize,
    refused_steers: usize,
    accepted_steers: usize,
    reconnects: usize,
    stops: usize,
}

fn run_history(case: &hegel::TestCase, required: &mut Coverage, varied: &mut ActionCounts) {
    let count = case.draw(gs::integers::<u8>().min_value(2).max_value(12));
    let actions = (0..count)
        .map(|_| match case.draw(gs::integers::<u8>().max_value(6)) {
            0 => Action::Request,
            1 => Action::Reconnect,
            2 => Action::Resolve,
            3 => Action::Answer,
            4 => Action::SteerRefused,
            5 => Action::SteerAccepted,
            _ => Action::Stop,
        })
        .collect::<Vec<_>>();
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(async {
            let repeats = case.draw(gs::integers::<u8>().min_value(2).max_value(4));
            let salt = case.draw(gs::integers::<u8>());
            exercise_critical_edges(repeats, salt)
                .await
                .record(required);
            drive(actions, varied).await;
        });
}

async fn drive(actions: Vec<Action>, counts: &mut ActionCounts) {
    let mut rig = Rig::new();
    let mut peer = rig.create().await;
    let primary = rig.offer(1, false);
    peer.answer("turn/start", json!({"turn":active()})).await;
    let mut expected = Model::default();
    let mut wait = None;
    let mut observed = (0, 0, 0, 0, 0);
    let mut ask = command();
    for (index, action) in actions.into_iter().enumerate() {
        expected.step(action);
        let sequence = u64::try_from(index).unwrap() + 2;
        match action {
            Action::Request => {
                if wait.is_none() {
                    ask["id"] = json!(observed.0 + 1)
                }
                peer.send(ask.clone()).await;
                if wait.is_none() {
                    let admitted = rig.admitted.recv().await.unwrap();
                    wait = Some(admitted.waiting_request().clone());
                    observed.0 += 1;
                }
            }
            Action::Reconnect => {
                drop(peer);
                peer = rig.reconnect().await;
                if wait.is_some() {
                    peer.send(ask.clone()).await;
                }
                peer.repair_history(vec![active()], vec![]).await;
            }
            Action::Resolve => {
                peer.send(json!({"method":"serverRequest/resolved","params":{"threadId":thread(),"requestId":ask["id"]}})).await;
                if let Some(key) = wait.take() {
                    assert_eq!(rig.ended.recv().await.unwrap().into_parts().0, key);
                    observed.1 += 1;
                }
            }
            Action::Answer => {
                if let Some(key) = wait.take() {
                    rig.approve(key.clone());
                    assert_eq!(
                        peer.receive().await,
                        json!({"id":ask["id"],"result":{"decision":"accept"}})
                    );
                    peer.send(json!({"method":"serverRequest/resolved","params":{"threadId":thread(),"requestId":ask["id"]}})).await;
                    assert_eq!(rig.ended.recv().await.unwrap().into_parts().0, key);
                    observed.2 += 1;
                }
            }
            Action::SteerRefused | Action::SteerAccepted => {
                let outcome = rig.offer(sequence, true);
                let request = peer.read("turn/steer").await;
                assert_eq!(request["params"]["expectedTurnId"], native());
                let expected_reply = if matches!(action, Action::SteerAccepted) {
                    peer.send(json!({"id":request["id"],"result":{"turnId":native()}}))
                        .await;
                    observed.4 += 1;
                    WireOutcome::Confirmed(())
                } else {
                    peer.send(
                        json!({"id":request["id"],"error":{"code":-32600,"message":"refusal"}}),
                    )
                    .await;
                    observed.3 += 1;
                    WireOutcome::Refused
                };
                assert!(matches!(outcome.await.unwrap(), WorkReply::Dispatch(
                    DispatchResult::SteerFinished { outcome, .. }) if outcome == expected_reply));
            }
            Action::Stop => {
                let cancel = auth(sequence, AuthorizationTarget::ExistingTurn { turn: turn() });
                let (reply, result) = receipt();
                let mut slot = Some(reply);
                let start = rig.binding.begin_cancel(
                    cancel.clone(),
                    &mut || ReplyAdmission::Reserved(slot.take().unwrap()),
                    Box::pin(std::future::pending()),
                );
                assert_eq!(start, CancelDrainStart::Waiting);
                assert_eq!(
                    result.await.unwrap(),
                    WorkReply::Dispatch(DispatchResult::CancelDrainFinished(cancel.clone()))
                );
                assert!(matches!(
                    rig.binding.send_cancel(cancel, CancelDrainWait::Drained),
                    DispatchResult::CancelTaken { .. }
                ));
                let interrupt = peer.answer("turn/interrupt", json!({})).await;
                assert_eq!(interrupt["turnId"], native());
                if let Some(key) = wait.take() {
                    assert_eq!(rig.ended.recv().await.unwrap().into_parts().0, key);
                    observed.1 += 1;
                }
                assert_eq!(observed.1, expected.resolved);
                assert!(expected.stopped);
                break;
            }
        }
        peer.fence().await;
        if matches!(action, Action::Reconnect) {
            counts.reconnects += 1;
        }
        assert_eq!(
            observed,
            (
                expected.asks,
                expected.resolved,
                expected.answered,
                expected.refused,
                expected.accepted
            )
        );
        assert!(rig.admitted.try_recv().is_err() && rig.ended.try_recv().is_err());
    }
    let mut ending = completion();
    if expected.stopped {
        ending["params"]["turn"]["status"] = json!("interrupted");
    }
    peer.send(ending).await;
    let WorkReply::Dispatch(DispatchResult::PromptFinished {
        outcome: WireOutcome::Confirmed(done),
        ..
    }) = primary.await.unwrap()
    else {
        panic!("no primary settlement")
    };
    assert_eq!(
        done.stop_reason,
        if expected.stopped {
            StopReason::Cancelled
        } else {
            StopReason::EndTurn
        }
    );
    if let Some(key) = wait {
        assert_eq!(rig.ended.recv().await.unwrap().into_parts().0, key);
        observed.1 += 1;
    }
    assert_eq!(
        usize::try_from(observed.0).unwrap(),
        observed.1 + observed.2
    );
    peer.fence().await;
    assert!(rig.admitted.try_recv().is_err() && rig.ended.try_recv().is_err());
    rig.finish().await;
    counts.histories += 1;
    counts.requests += observed.0;
    counts.answers += observed.2;
    counts.closed_without_answer += observed.1;
    counts.refused_steers += observed.3;
    counts.accepted_steers += observed.4;
    counts.stops += usize::from(expected.stopped);
}

// Each generated run includes the failure edges below. Drawn IDs, repeat counts
// and the arbitrary action sequence exercise different histories without relying
// on a lucky seed to reach a required observation.
#[derive(Debug, Default)]
struct Coverage {
    requests: u32,
    decisions: u32,
    closed: u32,
    open_cuts: u32,
    decided_cuts: u32,
    lost_writes: u32,
    offline_end: u32,
    offline_resolution: u32,
    stop_waiting: u32,
    steers: u32,
    restart: u32,
    loaded: u32,
    slow_receivers: u32,
    late_decisions: u32,
    late_leases: u32,
    long_threads: u32,
}
impl Coverage {
    fn record(self, totals: &mut Self) {
        assert_eq!(self.requests, 7);
        assert_eq!(self.requests, self.closed);
        assert_eq!(self.decisions, 3);
        assert_eq!(
            (self.open_cuts, self.decided_cuts, self.lost_writes),
            (1, 1, 1)
        );
        assert_eq!(
            (self.offline_end, self.offline_resolution, self.stop_waiting),
            (1, 1, 1)
        );
        assert_eq!((self.restart, self.loaded), (1, 1));
        assert!(self.steers >= 2);
        totals.requests += self.requests;
        totals.decisions += self.decisions;
        totals.closed += self.closed;
        totals.open_cuts += self.open_cuts;
        totals.decided_cuts += self.decided_cuts;
        totals.lost_writes += self.lost_writes;
        totals.offline_end += self.offline_end;
        totals.offline_resolution += self.offline_resolution;
        totals.stop_waiting += self.stop_waiting;
        totals.steers += self.steers;
        totals.restart += self.restart;
        totals.loaded += self.loaded;
        totals.slow_receivers += self.slow_receivers;
        totals.late_decisions += self.late_decisions;
        totals.late_leases += self.late_leases;
        totals.long_threads += self.long_threads;
    }
}
async fn exercise_critical_edges(repeats: u8, salt: u8) -> Coverage {
    let mut reach = Coverage::default();
    let mut rig = Rig::new();
    let mut peer = rig.create().await;
    let primary = rig.offer(1, false);
    peer.answer("turn/start", json!({"turn":active()})).await;
    for n in 0..repeats {
        let receipt = rig.offer(2 + u64::from(n), true);
        let params = peer.answer("turn/steer", json!({"turnId":native()})).await;
        assert_eq!(params["expectedTurnId"], native());
        assert!(matches!(
            receipt.await.unwrap(),
            WorkReply::Dispatch(DispatchResult::SteerFinished {
                outcome: WireOutcome::Confirmed(()),
                ..
            })
        ));
        reach.steers += 1;
    }
    let mut request = command();
    request["id"] = json!(format!("{salt}-{}", "q".repeat(2048)));
    peer.send(request.clone()).await;
    let first = rig.admitted.recv().await.unwrap().waiting_request().clone();
    reach.requests += 1;
    drop(peer);
    let mut next = rig.reconnect().await;
    next.send(request.clone()).await;
    next.repair_history(vec![active()], vec![]).await;
    next.fence().await;
    assert!(rig.admitted.try_recv().is_err() && rig.ended.try_recv().is_err());
    reach.open_cuts += 1;
    rig.approve(first.clone());
    reach.decisions += 1;
    next.cut_during_reply().await;
    reach.lost_writes += 1;
    let mut next = rig.reconnect().await;
    next.repair_history(vec![active()], vec![]).await;
    next.fence().await;
    rig.clock
        .advance(Duration::from_millis(2001 + u64::from(salt)))
        .unwrap();
    next.fence().await;
    assert!(rig.ended.try_recv().is_err());
    next.send(request.clone()).await;
    assert_eq!(
        next.receive().await,
        json!({"id":request["id"],"result":{"decision":"accept"}})
    );
    reach.decided_cuts += 1;
    next.fence().await;
    assert!(rig.admitted.try_recv().is_err());
    reach.late_decisions += 1;
    next.send(json!({"method":"serverRequest/resolved","params":{"threadId":thread(),"requestId":request["id"]}})).await;
    assert_eq!(rig.ended.recv().await.unwrap().into_parts().0, first);
    reach.closed += 1;
    next.send(command()).await;
    let unanswered = rig.admitted.recv().await.unwrap().waiting_request().clone();
    reach.requests += 1;
    // A peer resolved this unanswered request offline. No historical notification.
    drop(next);
    let mut next = rig.reconnect().await;
    next.repair_history(vec![active()], vec![]).await;
    next.fence().await;
    assert!(rig.ended.try_recv().is_err());
    rig.clock
        .advance(std::time::Duration::from_secs(2))
        .unwrap();
    assert_eq!(rig.ended.recv().await.unwrap().into_parts().0, unanswered);
    reach.closed += 1;
    reach.offline_resolution += 1;
    next.send(command()).await;
    let key = rig.admitted.recv().await.unwrap().waiting_request().clone();
    reach.requests += 1;
    drop(next);
    let mut next = rig.reconnect().await;
    next.repair_history(vec![completion()["params"]["turn"].clone()], vec![])
        .await;
    assert_eq!(rig.ended.recv().await.unwrap().into_parts().0, key);
    assert!(matches!(
        primary.await.unwrap(),
        WorkReply::Dispatch(DispatchResult::PromptFinished {
            outcome: WireOutcome::Confirmed(_),
            ..
        })
    ));
    reach.offline_end += 1;
    reach.closed += 1;
    next.fence().await;
    assert!(rig.ended.try_recv().is_err());
    rig.finish().await;

    let mut rig = Rig::new();
    let mut peer = rig.create().await;
    let primary = rig.offer(1, false);
    peer.answer("turn/start", json!({"turn":active()})).await;
    peer.send(command()).await;
    let stopped = rig.admitted.recv().await.unwrap().waiting_request().clone();
    reach.requests += 1;
    let cancel = auth(20, AuthorizationTarget::ExistingTurn { turn: turn() });
    let (reply, result) = receipt();
    let mut slot = Some(reply);
    assert_eq!(
        rig.binding.begin_cancel(
            cancel.clone(),
            &mut || ReplyAdmission::Reserved(slot.take().unwrap()),
            Box::pin(std::future::pending())
        ),
        CancelDrainStart::Waiting
    );
    assert_eq!(
        rig.ended.recv().await.unwrap().into_parts(),
        (
            stopped,
            switchboard_approval_ports::MacWaitCause::TurnStopRequested
        )
    );
    reach.closed += 1;
    assert_eq!(
        result.await.unwrap(),
        WorkReply::Dispatch(DispatchResult::CancelDrainFinished(cancel.clone()))
    );
    assert!(matches!(
        rig.binding.send_cancel(cancel, CancelDrainWait::Drained),
        DispatchResult::CancelTaken { .. }
    ));
    let interrupt = peer.read("turn/interrupt").await;
    assert_eq!(interrupt["params"]["turnId"], native());
    peer.send(json!({"method":"item/completed","params":{"threadId":thread(),"turnId":native(),"item":{"id":"item","type":"commandExecution","status":"declined"}}})).await;
    peer.send(json!({"id":interrupt["id"],"result":{}})).await;
    let mut ending = completion();
    ending["params"]["turn"]["status"] = json!("interrupted");
    peer.send(ending).await;
    peer.send(
        json!({"method":"serverRequest/resolved","params":{"threadId":thread(),"requestId":0}}),
    )
    .await;
    assert!(
        matches!(primary.await.unwrap(),WorkReply::Dispatch(DispatchResult::PromptFinished{outcome:WireOutcome::Confirmed(done),..}) if done.stop_reason==StopReason::Cancelled)
    );
    peer.fence().await;
    assert!(rig.ended.try_recv().is_err());
    reach.stop_waiting += 1;
    rig.finish().await;

    let mut rig = Rig::new();
    let mut peer = rig.create().await;
    let primary = rig.offer(1, false);
    peer.answer("turn/start", json!({"turn":active()})).await;
    peer.send(command()).await;
    let old = rig.admitted.recv().await.unwrap().waiting_request().clone();
    reach.requests += 1;
    rig.restart();
    drop(peer);
    rig.advance_reconnect().await;
    assert!(matches!(
        primary.await.unwrap(),
        WorkReply::Dispatch(DispatchResult::PromptFinished {
            outcome: WireOutcome::Unknown,
            ..
        })
    ));
    assert_eq!(rig.ended.recv().await.unwrap().into_parts().0, old);
    reach.closed += 1;
    rig.binding.retire(generation());
    let opened = rig.open(true);
    let mut peer = rig.accept().await;
    peer.resume_with_request(command()).await;
    peer.history(vec![active()], vec![]).await;
    let OpeningFact::Restored { run, .. } = opened.await.unwrap() else {
        panic!("no restore")
    };
    rig.activate(&mut peer, ActivationSetup::Restored(run))
        .await;
    assert!(matches!(
        rig.observations.recv().await,
        Some(LifecycleFact::ObservedActivity {
            activity: ObservedRunActivity::Running,
            ..
        })
    ));
    reach.loaded += 1;
    peer.fence().await;
    assert!(rig.admitted.try_recv().is_err());
    rig.clock
        .advance(Duration::from_millis(4999 - u64::from(salt)))
        .unwrap();
    let turn = rig.requested_turn().await;
    rig.observe_as(turn);
    let fresh = rig.admitted.recv().await.unwrap().waiting_request().clone();
    assert_ne!(old, fresh);
    reach.requests += 1;
    reach.restart += 1;
    rig.approve(fresh.clone());
    reach.decisions += 1;
    assert_eq!(
        peer.receive().await,
        json!({"id":0,"result":{"decision":"accept"}})
    );
    peer.send(command()).await;
    peer.fence().await;
    assert!(rig.admitted.try_recv().is_err());
    reach.late_leases += 1;
    peer.send(completion()).await;
    assert_eq!(rig.ended.recv().await.unwrap().into_parts().0, fresh);
    reach.closed += 1;
    peer.fence().await;
    assert!(rig.admitted.try_recv().is_err() && rig.ended.try_recv().is_err());
    rig.finish().await;
    slow_receiver_preserves_ready_repeat(salt).await;
    reach.requests += 1;
    reach.decisions += 1;
    reach.closed += 1;
    reach.slow_receivers += 1;
    recover_newest_turn(Cap::Pages, salt).await;
    reach.long_threads += 1;
    reach
}

async fn slow_receiver_preserves_ready_repeat(salt: u8) {
    let mut rig = Rig::new();
    let mut peer = rig.create().await;
    let primary = rig.offer(1, false);
    peer.answer("turn/start", json!({"turn":active()})).await;
    peer.send(command()).await;
    let original = rig.admitted.recv().await.unwrap().waiting_request().clone();
    drop(peer);
    let mut next = rig.reconnect().await;
    next.repair_history(vec![active()], vec![]).await;
    next.fence().await;
    let release = rig.hold_next_event();
    next.send(json!({"method":"item/completed","params":{"threadId":thread(),"turnId":native(),"item":{"type":"agentMessage","id":"slow","text":"buffered"}}})).await;
    assert!(matches!(
        rig.observations.recv().await,
        Some(LifecycleFact::StreamFlush { .. })
    ));
    // Both frames fit the pipe. The repeat is behind a ready notification.
    next.send(json!({"method":"thread/status/changed","params":{"threadId":thread()}}))
        .await;
    next.send(command()).await;
    rig.clock
        .advance(Duration::from_millis(2001 + u64::from(salt)))
        .unwrap();
    release.send(()).unwrap();
    next.fence().await;
    assert!(rig.admitted.try_recv().is_err() && rig.ended.try_recv().is_err());
    rig.approve(original.clone());
    assert_eq!(
        next.receive().await,
        json!({"id":0,"result":{"decision":"accept"}})
    );
    next.send(completion()).await;
    assert_eq!(rig.ended.recv().await.unwrap().into_parts().0, original);
    assert!(matches!(
        primary.await.unwrap(),
        WorkReply::Dispatch(DispatchResult::PromptFinished {
            outcome: WireOutcome::Confirmed(_),
            ..
        })
    ));
    next.fence().await;
    assert!(rig.admitted.try_recv().is_err() && rig.ended.try_recv().is_err());
    rig.finish().await;
}
