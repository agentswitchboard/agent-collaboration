use super::wire_fixture::*;
use serde_json::{Value, json};
use session_event_model::TypedItemFact;
use std::time::Duration;
use switchboard_approval_ports::MacWaitCause;
use switchboard_harness_contracts::{
    ActivationSetup, DispatchResult, LifecycleFact, ObservedRunActivity, OpeningFact,
    OpeningFailure, ProviderWireFailureKind, ReplayCompleteness, RestoredOpening,
    SessionObservation, StreamTurn, WireOutcome, WorkReply,
};

#[tokio::test]
async fn a_live_writer_and_missing_rollout_are_different_even_with_same_error_code() {
    let mut rig = Rig::new();
    for live in [true, false] {
        let reply = rig.open(true);
        let mut peer = rig.accept().await;
        let resume = peer.read("thread/resume").await;
        assert_eq!(resume["params"]["excludeTurns"], true);
        peer.send(json!({"id":resume["id"],"error":{"code":-32600,"message":"no rollout"}}))
            .await;
        let read = peer.read("thread/read").await;
        if live {
            peer.send(json!({"id":read["id"],"result":{"thread":{"id":thread(),"status":{"type":"notLoaded"}}}})).await;
            peer.history(vec![json!({"id":native(),"status":"completed"})],
                vec![json!({"turnId":native(),"item":{"id":"past","type":"agentMessage","text":"before"}})]).await;
            let Some(LifecycleFact::Replay { history, .. }) = rig.observations.recv().await else {
                panic!("missing read-only history")
            };
            assert_eq!(history.len(), 4);
            assert!(
                matches!(history.first(), Some(SessionObservation::Item(TypedItemFact::Drafted { correlation, .. })) if correlation.source_key == session_event_model::SourceItemKey::AgentNamed("past".into()))
            );
            assert!(
                matches!(history.get(2), Some(SessionObservation::Item(TypedItemFact::Drafted {
                body: session_event_model::DraftItemBody::Session(switchboard_session_payloads::SessionBody::Notice { text }),..
            })) if text == "This Codex chat is currently open in another terminal; history is read-only until that terminal exits.")
            );
        } else {
            peer.send(json!({"id":read["id"],"error":{"code":-32600,"message":"thread not found"}}))
                .await
        }
        let OpeningFact::RestoreFailed { failure, .. } = reply.await.unwrap() else {
            panic!("unexpected restore")
        };
        match failure {
            OpeningFailure::Refused(reason) if live => assert_eq!(
                reason.kind,
                ProviderWireFailureKind::Recognized {
                    explanation: "live elsewhere"
                }
            ),
            OpeningFailure::ProviderError(reason) if !live => {
                assert_eq!(reason.kind, ProviderWireFailureKind::SessionNotFound)
            }
            other => panic!("wrong refusal {other:?}"),
        }
    }
    rig.finish().await
}
#[tokio::test]
async fn a_socket_cut_before_the_first_turn_does_not_start_a_replacement() {
    let mut rig = Rig::new();
    let mut peer = rig.create().await;
    peer.fence().await;
    drop(peer);
    let Some(LifecycleFact::StreamFlush { observations, .. }) = rig.observations.recv().await
    else {
        panic!("expected notice")
    };
    assert!(
        matches!(observations.first(),Some(SessionObservation::Item(TypedItemFact::Drafted{body:session_event_model::DraftItemBody::Session(switchboard_session_payloads::SessionBody::Notice{text}),..})) if text.contains("before its first turn"))
    );
    assert!(matches!(
        rig.observations.recv().await,
        Some(LifecycleFact::RunObservationFailed { .. })
    ));
    rig.finish().await
}

#[tokio::test]
async fn missing_header_for_an_acknowledged_turn_never_leaves_the_caller_waiting() {
    let mut rig = Rig::new();
    let mut peer = rig.create().await;
    let primary = rig.offer(1, false);
    peer.answer("turn/start", json!({"turn":active()})).await;
    peer.fence().await;
    drop(peer);
    let mut next = rig.reconnect().await;
    next.history(vec![], vec![]).await;
    assert!(matches!(
        primary.await.unwrap(),
        WorkReply::Dispatch(DispatchResult::PromptFinished {
            outcome: WireOutcome::Unknown,
            ..
        })
    ));
    assert!(matches!(
        rig.observations.recv().await,
        Some(LifecycleFact::RunObservationFailed { .. })
    ));
    rig.finish().await;
}

#[tokio::test]
async fn stale_and_standalone_requests_cannot_borrow_the_active_turn() {
    let mut rig = Rig::new();
    let mut peer = rig.create().await;
    let result = rig.offer(1, false);
    peer.answer("turn/start", json!({"turn":active()})).await;
    let mut stale = command();
    stale["params"]["turnId"] = json!("prior");
    peer.send(stale).await;
    assert_eq!(
        peer.receive().await,
        json!({"id":0,"result":{"decision":"decline"}})
    );
    peer.send(json!({"id":"0","method":"mcpServer/elicitation/request","params":{"mode":"form","threadId":thread(),"serverName":"demo","turnId":null,"message":"confirm","requestedSchema":{"type":"object","properties":{}}}})).await;
    assert_eq!(
        peer.receive().await,
        json!({"id":"0","result":{"action":"decline"}})
    );
    assert!(rig.admitted.try_recv().is_err());
    peer.send(completion()).await;
    assert!(matches!(
        result.await.unwrap(),
        WorkReply::Dispatch(DispatchResult::PromptFinished {
            outcome: WireOutcome::Confirmed(_),
            ..
        })
    ));
    rig.finish().await;
}

#[tokio::test]
async fn consecutive_steers_settle_before_the_prompt_and_a_lost_answer_is_unknown() {
    let mut rig = Rig::new();
    let mut peer = rig.create().await;
    let mut primary = rig.offer(1, false);
    peer.answer("turn/start", json!({"turn":active()})).await;
    for seq in [2, 3] {
        let steer = rig.offer(seq, true);
        let request = peer.answer("turn/steer", json!({"turnId":native()})).await;
        assert_eq!(request["expectedTurnId"], native());
        assert_eq!(
            steer.await.unwrap(),
            WorkReply::Dispatch(DispatchResult::SteerFinished {
                authorization: auth(
                    seq,
                    switchboard_harness_contracts::AuthorizationTarget::ExistingTurn {
                        turn: turn()
                    }
                ),
                outcome: WireOutcome::Confirmed(())
            })
        );
        assert!(primary.try_recv().is_err());
    }
    let lost = rig.offer(4, true);
    peer.read("turn/steer").await;
    drop(peer);
    assert!(matches!(
        lost.await.unwrap(),
        WorkReply::Dispatch(DispatchResult::SteerFinished {
            outcome: WireOutcome::Unknown,
            ..
        })
    ));
    let mut next = rig.reconnect().await;
    next.repair_history(vec![active()], vec![]).await;
    next.send(completion()).await;
    assert!(matches!(
        primary.await.unwrap(),
        WorkReply::Dispatch(DispatchResult::PromptFinished {
            outcome: WireOutcome::Confirmed(_),
            ..
        })
    ));
    rig.finish().await;
}
fn user(client: &Value) -> Value {
    json!({"turnId":native(),"item":{"type":"userMessage","id":"user","clientId":client,"content":[{"type":"text","text":"input-1"}]}})
}
fn agent() -> Value {
    json!({"turnId":native(),"item":{"type":"agentMessage","id":"agent","text":"recovered"}})
}
#[tokio::test]
async fn lost_start_reply_is_correlated_by_client_id_without_retry() {
    for found in [false, true] {
        let mut rig = Rig::new();
        let mut peer = rig.create().await;
        let result = rig.offer(1, false);
        let start = peer.read("turn/start").await;
        drop(peer);
        let mut next = rig.reconnect().await;
        let client = if found {
            start["params"]["clientUserMessageId"].clone()
        } else {
            json!("foreign")
        };
        next.repair_history(
            vec![completion()["params"]["turn"].clone()],
            vec![agent(), user(&client)],
        )
        .await;
        let WorkReply::Dispatch(DispatchResult::PromptFinished { outcome, .. }) =
            result.await.unwrap()
        else {
            panic!("missing settlement")
        };
        if found {
            assert!(
                matches!(outcome,WireOutcome::Confirmed(ref done) if done.response=="recovered")
            )
        } else {
            assert_eq!(outcome, WireOutcome::Unknown)
        }
        next.fence().await;
        rig.finish().await
    }
}
#[tokio::test]
async fn only_unanswered_requests_expire_after_two_seconds_without_a_repeat() {
    for repeat_at in [Some(1999), Some(2001), None] {
        let mut rig = Rig::new();
        let mut peer = rig.create().await;
        let primary = rig.offer(1, false);
        peer.answer("turn/start", json!({"turn":active()})).await;
        peer.send(command()).await;
        let original = rig.admitted.recv().await.unwrap().waiting_request().clone();
        let answer = json!({"id":0,"result":{"decision":"accept"}});
        if repeat_at.is_some() {
            rig.approve(original.clone());
            assert_eq!(peer.receive().await, answer);
        }
        drop(peer);
        let mut next = rig.reconnect().await;
        next.repair_history(vec![active()], vec![]).await;
        next.fence().await;
        rig.clock.advance(Duration::from_millis(1999)).unwrap();
        next.fence().await;
        assert!(rig.ended.try_recv().is_err(), "closed before the deadline");
        let current = if let Some(at) = repeat_at {
            rig.clock.advance(Duration::from_millis(at - 1999)).unwrap();
            next.fence().await;
            assert!(rig.ended.try_recv().is_err(), "decided request expired");
            next.send(command()).await;
            assert_eq!(next.receive().await, answer);
            next.send(command()).await;
            next.fence().await;
            rig.clock.advance(Duration::from_millis(1)).unwrap();
            original
        } else {
            rig.clock.advance(Duration::from_millis(1)).unwrap();
            assert_eq!(
                rig.ended.recv().await.unwrap().into_parts(),
                (original.clone(), MacWaitCause::AgentAskWithdrawn)
            );
            rig.assert_fenced(original.clone());
            next.send(command()).await;
            next.fence().await;
            let fresh = rig.admitted.try_recv().unwrap().waiting_request().clone();
            assert_ne!(original, fresh);
            fresh
        };
        next.fence().await;
        assert!(rig.admitted.try_recv().is_err() && rig.ended.try_recv().is_err());
        next.send(completion()).await;
        assert_eq!(rig.ended.recv().await.unwrap().into_parts().0, current);
        assert!(matches!(
            primary.await.unwrap(),
            WorkReply::Dispatch(DispatchResult::PromptFinished {
                outcome: WireOutcome::Confirmed(_),
                ..
            })
        ));
        next.fence().await;
        assert!(rig.ended.try_recv().is_err());
        rig.finish().await;
    }
}

#[tokio::test]
async fn reoffer_received_during_a_steer_counts_even_if_the_rpc_finishes_late() {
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
    let steer = rig.offer(2, true);
    let request = next.read("turn/steer").await;
    rig.clock.advance(Duration::from_millis(1999)).unwrap();
    next.send(command()).await;
    // Draining more than one pipe capacity proves the preceding request was read.
    next.send(json!({"method":"thread/status/changed","params":{"padding":"x".repeat(2048)}}))
        .await;
    rig.clock.advance(Duration::from_millis(2)).unwrap();
    next.send(json!({"id":request["id"],"result":{"turnId":native()}}))
        .await;
    assert!(matches!(
        steer.await.unwrap(),
        WorkReply::Dispatch(DispatchResult::SteerFinished {
            outcome: WireOutcome::Confirmed(()),
            ..
        })
    ));
    next.fence().await;
    assert!(
        rig.ended.try_recv().is_err(),
        "timely buffered request lost"
    );
    assert!(rig.admitted.try_recv().is_err());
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

#[tokio::test]
async fn approval_survives_a_cut_and_resolution_either_side_of_the_ending() {
    for ended_offline in [false, true] {
        let mut rig = Rig::new();
        let mut peer = rig.create().await;
        let result = rig.offer(1, false);
        let start = peer.answer("turn/start", json!({"turn":active()})).await;
        peer.send(command()).await;
        let ask = rig.admitted.recv().await.unwrap();
        drop(peer);
        let mut next = rig.reconnect().await;
        let header = if ended_offline {
            completion()["params"]["turn"].clone()
        } else {
            active()
        };
        if !ended_offline {
            next.send(command()).await
        }
        next.repair_history(vec![header], vec![user(&start["clientUserMessageId"])])
            .await;
        next.fence().await;
        assert!(rig.admitted.try_recv().is_err());
        if !ended_offline {
            next.send(json!({"method":"serverRequest/resolved","params":{"threadId":thread(),"requestId":0}})).await;
        }
        next.fence().await;
        let (wait, cause) = rig
            .ended
            .try_recv()
            .expect("end must not require clock advancement")
            .into_parts();
        assert_eq!(ask.waiting_request(), &wait);
        assert_eq!(cause, MacWaitCause::AgentAskWithdrawn);
        if !ended_offline {
            next.send(completion()).await
        }
        assert!(matches!(
            result.await.unwrap(),
            WorkReply::Dispatch(DispatchResult::PromptFinished {
                outcome: WireOutcome::Confirmed(_),
                ..
            })
        ));
        next.fence().await;
        assert!(rig.ended.try_recv().is_err());
        rig.finish().await
    }
}
#[tokio::test]
async fn steer_refusals_never_credit_the_prompt_or_send_a_replacement() {
    let mut rig = Rig::new();
    let mut peer = rig.create().await;
    let primary = rig.offer(1, false);
    peer.answer("turn/start", json!({"turn":active()})).await;
    for (seq, message) in [
        (2, "no active turn to steer"),
        (3, "wrong expected turn id"),
        (4, "wrong expected turn id"),
        (5, "no active turn to steer"),
    ] {
        let result = rig.offer(seq, true);
        let steer = peer.read("turn/steer").await;
        assert_eq!(steer["params"]["expectedTurnId"], native());
        peer.send(json!({"id":steer["id"],"error":{"code":-32600,"message":message}}))
            .await;
        assert!(matches!(
            result.await.unwrap(),
            WorkReply::Dispatch(DispatchResult::SteerFinished {
                outcome: WireOutcome::Refused,
                ..
            })
        ));
    }
    peer.send(completion()).await;
    assert!(matches!(
        primary.await.unwrap(),
        WorkReply::Dispatch(DispatchResult::PromptFinished {
            outcome: WireOutcome::Confirmed(_),
            ..
        })
    ));
    for n in 6..8 {
        let refused = rig.offer(n, true);
        assert!(matches!(
            refused.await.unwrap(),
            WorkReply::Dispatch(DispatchResult::SteerNeedsPrompt(_))
        ));
    }
    let fallback = rig.offer_with_idle(
        8,
        true,
        switchboard_harness_contracts::SteerIdlePolicy::AllowOwnerPrompt,
    );
    assert!(matches!(fallback.await.unwrap(), WorkReply::Dispatch(
        DispatchResult::PromptRequired {authorization, replacement_turn}
    ) if authorization == auth(8,switchboard_harness_contracts::AuthorizationTarget::ExistingTurn{turn:turn()}) && replacement_turn != turn()));
    peer.fence().await;
    rig.finish().await
}
#[tokio::test]
async fn interleaved_pages_and_live_turn_emit_one_copy() {
    let mut rig = Rig::new();
    let result = rig.open(true);
    let mut peer = rig.accept().await;
    peer.resume().await;
    let params = peer
        .answer(
            "thread/turns/list",
            json!({"data":[active()],"nextCursor":"turns"}),
        )
        .await;
    assert_eq!(params["sortDirection"], "desc");
    peer.send(json!({"method":"turn/started","params":{"threadId":thread(),"turn":active()}}))
        .await;
    assert_eq!(
        peer.answer(
            "thread/turns/list",
            json!({"data":[{"id":"old","status":"completed"}],"nextCursor":null})
        )
        .await["cursor"],
        "turns"
    );
    let row = user(&json!("another-client"));
    peer.answer(
        "thread/items/list",
        json!({"data":[row,{"turnId":"bad"}],"nextCursor":"items"}),
    )
    .await;
    peer.send(json!({"method":"item/completed","params":{"threadId":thread(),"turnId":native(),"item":row["item"]}})).await;
    assert_eq!(
        peer.answer(
            "thread/items/list",
            json!({"data":[{"turnId":"old","item":{"type":"agentMessage","id":"earlier","text":"first"}}],"nextCursor":null})
        )
        .await["cursor"],
        "items"
    );
    let OpeningFact::Restored {
        run,
        opening: RestoredOpening::Loaded { replay, .. },
    } = result.await.unwrap()
    else {
        panic!("history failed")
    };
    assert!(
        matches!(replay,ReplayCompleteness::Incomplete{skipped_updates} if skipped_updates.get()==1)
    );
    let Some(LifecycleFact::Replay { history, .. }) = rig.observations.recv().await else {
        panic!("no replay")
    };
    let ids: Vec<_> = history
        .iter()
        .filter_map(|observation| match observation {
            SessionObservation::Item(TypedItemFact::Completed { correlation }) => {
                Some(correlation.source_key.clone())
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        ids,
        ["earlier", "user"].map(|id| session_event_model::SourceItemKey::AgentNamed(id.into()))
    );
    rig.activate(&mut peer, ActivationSetup::Restored(run))
        .await;
    peer.send(json!({"method":"item/completed","params":{"threadId":thread(),"turnId":native(),"item":agent()["item"]}})).await;
    peer.send(completion()).await;
    assert!(matches!(
        rig.observations.recv().await,
        Some(LifecycleFact::ObservedActivity {
            activity: ObservedRunActivity::Running,
            ..
        })
    ));
    rig.requested_turn().await;
    assert!(
        matches!(rig.observations.recv().await,Some(LifecycleFact::StreamFlush{turn:StreamTurn::Observed(None),observations,..}) if observations.len()==2)
    );
    assert!(matches!(
        rig.observations.recv().await,
        Some(LifecycleFact::ObservedActivity {
            activity: ObservedRunActivity::Idle,
            ..
        })
    ));
    rig.finish().await
}

#[tokio::test]
async fn a_full_reader_and_backpressured_writer_deliver_one_answer() {
    let mut rig = Rig::new();
    let mut peer = rig.create().await;
    let result = rig.offer(1, false);
    peer.answer("turn/start", json!({"turn":active()})).await;
    let mut ask = command();
    // Neither the request nor the matching reply fits in the 512-byte pipe.
    let key = "k".repeat(2048);
    ask["id"] = json!(key);
    peer.send(ask.clone()).await;
    let wait = rig.admitted.recv().await.unwrap().waiting_request().clone();
    let steer = rig.offer(2, true);
    let call = peer.read("turn/steer").await;
    // Fill the complete interleaved-notification budget while the RPC is outstanding.
    for n in 0..512 {
        peer.send(
            json!({"method":"thread/status/changed","params":{"threadId":thread(),"sequence":n}}),
        )
        .await;
    }
    rig.approve(wait);
    peer.send(json!({"id":call["id"],"error":{"code":-32600,"message":"not accepted"}}))
        .await;
    assert!(matches!(
        steer.await.unwrap(),
        WorkReply::Dispatch(DispatchResult::SteerFinished {
            outcome: WireOutcome::Refused,
            ..
        })
    ));
    let reply = peer.receive().await;
    assert_eq!(reply, json!({"id":key,"result":{"decision":"accept"}}));
    peer.send(ask).await;
    peer.fence().await;
    assert!(rig.admitted.try_recv().is_err());
    peer.send(completion()).await;
    assert!(matches!(
        result.await.unwrap(),
        WorkReply::Dispatch(DispatchResult::PromptFinished {
            outcome: WireOutcome::Confirmed(_),
            ..
        })
    ));
    rig.finish().await
}
