//! Model one live turn using input receipts and server-side observations, independently
//! of the run ledger, the state tables and the implementation's deduplication keys.
use super::{fixture::receipt, wire_fixture::*};
use hegel::generators as gs;
use serde_json::json;
use switchboard_harness_contracts::{
    AuthorizationTarget, CancelDrainStart, CancelDrainWait, DispatchResult, ReplyAdmission,
    StopReason, WireOutcome, WorkReply,
};

#[derive(Clone, Copy, Debug)]
enum Action {
    Request,
    Reconnect,
    Resolve,
    Answer,
    Steer,
    Stop,
}
#[derive(Default)]
struct Model {
    outstanding: Option<i64>,
    asks: i64,
    resolved: usize,
    answered: usize,
    refused: usize,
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
            Action::Steer => self.refused += 1,
            Action::Stop if self.outstanding.is_none() => self.stopped = true,
            _ => {}
        }
    }
}

#[hegel::test(test_cases = 300)]
fn drawn_wire_history(case: hegel::TestCase) {
    let count = case.draw(gs::integers::<u8>().min_value(2).max_value(12));
    let actions = (0..count)
        .map(|_| match case.draw(gs::integers::<u8>().max_value(5)) {
            0 => Action::Request,
            1 => Action::Reconnect,
            2 => Action::Resolve,
            3 => Action::Answer,
            4 => Action::Steer,
            _ => Action::Stop,
        })
        .collect::<Vec<_>>();
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(drive(actions));
}

async fn drive(actions: Vec<Action>) {
    let mut rig = Rig::new();
    let mut peer = rig.create().await;
    let primary = rig.offer(1, false);
    peer.answer("turn/start", json!({"turn":active()})).await;
    let mut expected = Model::default();
    let mut wait = None;
    let mut observed = (0, 0, 0, 0);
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
                peer.history(vec![active()], vec![]).await;
                if wait.is_some() {
                    peer.send(ask.clone()).await;
                }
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
                    rig.approve(key);
                    assert_eq!(
                        peer.receive().await,
                        json!({"id":ask["id"],"result":{"decision":"accept"}})
                    );
                    observed.2 += 1;
                }
            }
            Action::Steer => {
                let outcome = rig.offer(sequence, true);
                let request = peer.read("turn/steer").await;
                assert_eq!(request["params"]["expectedTurnId"], native());
                peer.send(json!({"id":request["id"],"error":{"code":-32600,"message":"refusal"}}))
                    .await;
                assert!(matches!(
                    outcome.await.unwrap(),
                    WorkReply::Dispatch(DispatchResult::SteerFinished {
                        outcome: WireOutcome::Refused,
                        ..
                    })
                ));
                observed.3 += 1;
            }
            Action::Stop if wait.is_none() => {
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
                assert!(expected.stopped);
                break;
            }
            Action::Stop => {}
        }
        peer.fence().await;
        assert_eq!(
            observed,
            (
                expected.asks,
                expected.resolved,
                expected.answered,
                expected.refused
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
        peer.send(json!({"method":"serverRequest/resolved","params":{"threadId":thread(),"requestId":ask["id"]}})).await;
        assert_eq!(rig.ended.recv().await.unwrap().into_parts().0, key);
    }
    rig.finish().await
}
