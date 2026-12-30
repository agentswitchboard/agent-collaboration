//! Race pins for the opening, request and retirement boundaries.
use super::{
    fixture::{id, receipt},
    wire_fixture::*,
};
use serde_json::json;
use session_event_model::{DraftItemBody, TypedItemFact};
use switchboard_approval_ports::MacWaitCause;
use switchboard_harness_contracts::{
    ActivationSetup, CloseAttempt, CloseFact, DispatchResult, LifecycleFact, ObservedRunActivity,
    OpeningFact, ReplayCompleteness, RestoredOpening, RunAttempt, SessionObservation, TurnId,
    TurnMembership, WireOutcome, WorkReply,
};
use switchboard_session_payloads::SessionBody;

#[tokio::test]
async fn authenticated_open_and_repair_use_session_http_headers_without_a_command() {
    for restore in [false, true] {
        let endpoint = codex_app_server_harness::StdioBridge {
            name: "router".into(),
            url: "http://127.0.0.1:8080/mcp".into(),
            executable: "/unused".into(),
            arguments: vec![],
        };
        let mut rig = Rig::with_endpoint(None, Some(endpoint));
        let auth = switchboard_harness_contracts::McpSessionAuth::new("fixture-only");
        let opening = rig.open_with_auth(restore, Some(auth));
        let mut peer = rig.accept().await;
        let method = if restore {
            "thread/resume"
        } else {
            "thread/start"
        };
        let expected = json!({"router":{
            "url":"http://127.0.0.1:8080/mcp",
            "http_headers":{"Authorization":"Bearer fixture-only"}
        }});
        let params = peer.answer(method, json!({"thread":{"id":thread()}})).await;
        assert_eq!(params["config"]["mcp_servers"], expected);
        if !restore {
            assert!(matches!(
                opening.await.unwrap(),
                OpeningFact::Created { .. }
            ));
            rig.finish().await;
            continue;
        }
        peer.history(vec![active()], vec![]).await;
        let OpeningFact::Restored { run, .. } = opening.await.unwrap() else {
            panic!("restore failed")
        };
        rig.activate(&mut peer, ActivationSetup::Restored(run))
            .await;
        peer.fence().await;
        drop(peer);
        rig.advance_reconnect().await;
        let mut repaired = rig.accept().await;
        let params = repaired
            .answer("thread/resume", json!({"thread":{"id":thread()}}))
            .await;
        assert_eq!(params["config"]["mcp_servers"], expected);
        repaired.history(vec![active()], vec![]).await;
        repaired.fence().await;
        rig.finish().await;
    }
}

#[tokio::test]
async fn not_offered_leaves_the_wire_live_until_retirement() {
    let mut rig = Rig::new();
    let mut peer = rig.create().await;
    let attempt = RunAttempt {
        generation: generation(),
        attempt: CloseAttempt(id(90)),
    };
    let (reply, closed) = receipt();
    rig.binding.close(attempt, reply).unwrap();
    assert_eq!(
        closed.await.unwrap(),
        CloseFact::NotOffered { run: attempt }
    );
    let primary = rig.offer(1, false);
    peer.answer("turn/start", json!({"turn":active()})).await;
    peer.send(completion()).await;
    assert!(matches!(
        primary.await.unwrap(),
        WorkReply::Dispatch(DispatchResult::PromptFinished {
            outcome: WireOutcome::Confirmed(_),
            ..
        })
    ));
    rig.binding.retire(generation());
    assert_eq!(
        peer.read("thread/unsubscribe").await["params"]["threadId"],
        thread()
    );
    rig.finish().await;
}
#[tokio::test]
async fn retirement_releases_the_opening_synchronously() {
    let mut rig = Rig::new();
    let prior = rig.open(true);
    let mut old = rig.accept().await;
    old.read("thread/resume").await;
    rig.binding.retire(generation());
    let current = rig.open(true);
    assert!(prior.await.is_err());
    let mut peer = rig.accept().await;
    peer.resume().await;
    peer.history(vec![], vec![]).await;
    assert!(matches!(
        current.await.unwrap(),
        OpeningFact::Restored { .. }
    ));
    rig.finish().await;
}
#[tokio::test]
async fn refused_first_turn_does_not_make_a_rollout() {
    let mut rig = Rig::new();
    let mut peer = rig.create().await;
    let primary = rig.offer(1, false);
    let request = peer.read("turn/start").await;
    peer.send(json!({"id":request["id"],"error":{"code":-32600,"message":"not admitted"}}))
        .await;
    assert!(matches!(
        primary.await.unwrap(),
        WorkReply::Dispatch(DispatchResult::PromptFinished {
            outcome: WireOutcome::Refused,
            ..
        })
    ));
    drop(peer);
    assert!(matches!(
        rig.observations.recv().await,
        Some(LifecycleFact::StreamFlush { .. })
    ));
    assert!(matches!(
        rig.observations.recv().await,
        Some(LifecycleFact::RunObservationFailed { .. })
    ));
    rig.finish().await
}
#[tokio::test]
async fn changed_socket_exits_repair_at_first_lookup_and_releases_the_wait() {
    let mut rig = Rig::new();
    let mut peer = rig.create().await;
    let primary = rig.offer(1, false);
    peer.answer("turn/start", json!({"turn":active()})).await;
    peer.send(command()).await;
    let wait = rig.admitted.recv().await.unwrap();
    rig.migrate();
    drop(peer);
    rig.advance_reconnect().await;
    assert_eq!(
        rig.ended.recv().await.unwrap().into_parts(),
        (
            wait.waiting_request().clone(),
            MacWaitCause::AgentConnectionLost
        )
    );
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
async fn content_change_fences_the_old_answer_and_asks_again() {
    let mut rig = Rig::new();
    let mut peer = rig.load_running().await;
    peer.send(command()).await;
    let old = rig.admitted.recv().await.unwrap();
    let mut changed = command();
    changed["params"]["command"] = json!("echo changed");
    peer.send(changed).await;
    assert_eq!(
        rig.ended.recv().await.unwrap().into_parts(),
        (
            old.waiting_request().clone(),
            MacWaitCause::AgentConnectionLost
        )
    );
    let new = rig.admitted.recv().await.unwrap();
    assert_ne!(new.waiting_request(), old.waiting_request());
    rig.approve(new.waiting_request().clone());
    assert_eq!(
        peer.receive().await,
        json!({"id":0,"result":{"decision":"accept"}})
    );
    peer.send(completion()).await;
    assert_eq!(
        rig.ended.recv().await.unwrap().into_parts().0,
        *new.waiting_request()
    );
    peer.fence().await;
    assert!(rig.ended.try_recv().is_err());
    rig.finish().await
}
#[tokio::test]
async fn a_loaded_turn_without_a_lease_declines_and_reports_why() {
    let mut rig = Rig::new();
    let opening = rig.open(true);
    let mut peer = rig.accept().await;
    peer.resume_with_request(command()).await;
    peer.history(vec![active()], vec![]).await;
    let OpeningFact::Restored { run, .. } = opening.await.unwrap() else {
        panic!("no restore")
    };
    rig.activate(&mut peer, ActivationSetup::Restored(run))
        .await;
    peer.fence().await;
    rig.clock
        .advance(std::time::Duration::from_millis(4999))
        .unwrap();
    peer.send(command()).await;
    peer.fence().await;
    assert!(rig.admitted.try_recv().is_err());
    rig.clock
        .advance(std::time::Duration::from_millis(1))
        .unwrap();
    assert_eq!(
        peer.receive().await,
        json!({"id":0,"result":{"decision":"decline"}})
    );
    assert!(matches!(
        rig.observations.recv().await,
        Some(LifecycleFact::ObservedActivity {
            activity: ObservedRunActivity::Running,
            ..
        })
    ));
    assert!(
        matches!(rig.observations.recv().await,Some(LifecycleFact::StreamFlush{observations,..}) if format!("{observations:?}").contains("no approval lease"))
    );
    assert!(rig.admitted.try_recv().is_err());
    rig.finish().await
}
#[tokio::test]
async fn overflow_during_a_page_walk_keeps_completion_and_reports_omissions() {
    let mut rig = Rig::new();
    let opening = rig.open(true);
    let mut peer = rig.accept().await;
    peer.resume().await;
    peer.answer(
        "thread/turns/list",
        json!({"data":[active()],"nextCursor":null}),
    )
    .await;
    let page = peer.read("thread/items/list").await;
    peer.send(completion()).await;
    for n in 0..520 {
        peer.send(
            json!({"method":"thread/status/changed","params":{"threadId":thread(),"sequence":n}}),
        )
        .await
    }
    peer.send(json!({"id":page["id"],"result":{"data":[{"turnId":native(),"item":{"id":"deferred"},"outputDeferred":true}],"nextCursor":null}})).await;
    let OpeningFact::Restored {
        run,
        opening: RestoredOpening::Loaded { replay, .. },
    } = opening.await.unwrap()
    else {
        panic!("lost opening")
    };
    assert!(
        matches!(replay,ReplayCompleteness::Incomplete{skipped_updates} if skipped_updates.get()==10)
    );
    rig.activate(&mut peer, ActivationSetup::Restored(run))
        .await;
    for expected in [ObservedRunActivity::Running, ObservedRunActivity::Idle] {
        assert!(
            matches!(rig.observations.recv().await,Some(LifecycleFact::ObservedActivity{activity,..}) if activity==expected)
        );
    }
    peer.fence().await;
    rig.finish().await
}

#[tokio::test]
async fn row_limit_reports_the_omitted_older_items_across_pages() {
    let mut rig = Rig::new();
    let opening = rig.open(true);
    let mut peer = rig.accept().await;
    peer.resume().await;
    peer.answer(
        "thread/turns/list",
        json!({"data":[{"id":"prior","status":"completed"}],"nextCursor":null}),
    )
    .await;
    for page in 0..373 {
        let rows=(0..11).map(|n|json!({"turnId":"prior","item":{"type":"agentMessage","id":format!("item-{}",4102 - (page*11+n)),"text":"x"}})).collect::<Vec<_>>();
        let cursor = if page == 372 {
            serde_json::Value::Null
        } else {
            json!(format!("page-{}", page + 1))
        };
        let params = peer
            .answer(
                "thread/items/list",
                json!({"data":rows,"nextCursor":cursor}),
            )
            .await;
        if page != 0 {
            assert_eq!(params["cursor"], format!("page-{page}"))
        }
    }
    let OpeningFact::Restored {
        opening: RestoredOpening::Loaded { replay, .. },
        ..
    } = opening.await.unwrap()
    else {
        panic!("no replay")
    };
    // 4,103 items. The separate header does not consume an item slot.
    assert!(
        matches!(replay,ReplayCompleteness::Incomplete{skipped_updates} if skipped_updates.get()==7)
    );
    let Some(LifecycleFact::Replay { history, .. }) = rig.observations.recv().await else {
        panic!("no history")
    };
    assert_eq!(history.len(), 2 * 4096);
    for (event, id) in [(history.get(1), "item-7"), (history.last(), "item-4102")] {
        assert!(
            matches!(event, Some(SessionObservation::Item(session_event_model::TypedItemFact::Completed {correlation})) if correlation.source_key == session_event_model::SourceItemKey::AgentNamed(id.into()))
        );
    }
    rig.finish().await
}

#[tokio::test]
async fn a_missing_repair_snapshot_fences_the_outstanding_wait() {
    let mut rig = Rig::new();
    let mut peer = rig.create().await;
    let primary = rig.offer(1, false);
    peer.answer("turn/start", json!({"turn":active()})).await;
    peer.send(command()).await;
    let wait = rig.admitted.recv().await.unwrap().waiting_request().clone();
    drop(peer);
    let mut next = rig.reconnect().await;
    next.history(vec![], vec![]).await;
    assert!(matches!(
        rig.observations.recv().await,
        Some(LifecycleFact::RunObservationFailed { .. })
    ));
    assert!(matches!(
        primary.await.unwrap(),
        WorkReply::Dispatch(DispatchResult::PromptFinished {
            outcome: WireOutcome::Unknown,
            ..
        })
    ));
    rig.assert_fenced(wait);
    rig.finish().await
}

#[tokio::test]
async fn decision_handed_over_during_repair_waits_for_a_late_matching_request() {
    let mut rig = Rig::new();
    let mut peer = rig.create().await;
    let primary = rig.offer(1, false);
    peer.answer("turn/start", json!({"turn":active()})).await;
    peer.send(command()).await;
    let wait = rig.admitted.recv().await.unwrap().waiting_request().clone();
    drop(peer);
    rig.advance_reconnect().await;
    // The replacement WebSocket cannot handshake until the scripted peer accepts it.
    rig.approve(wait.clone());
    let mut next = rig.accept().await;
    next.resume().await;
    next.history(vec![active()], vec![]).await;
    next.fence().await;
    rig.clock
        .advance(std::time::Duration::from_secs(10))
        .unwrap();
    next.fence().await;
    assert!(rig.ended.try_recv().is_err());
    next.send(command()).await;
    assert_eq!(
        next.receive().await,
        json!({"id":0,"result":{"decision":"accept"}})
    );
    next.send(command()).await;
    next.fence().await;
    assert!(rig.admitted.try_recv().is_err());
    next.send(completion()).await;
    assert_eq!(rig.ended.recv().await.unwrap().into_parts().0, wait);
    assert!(matches!(
        primary.await.unwrap(),
        WorkReply::Dispatch(DispatchResult::PromptFinished {
            outcome: WireOutcome::Confirmed(_),
            ..
        })
    ));
    rig.finish().await;
}

#[tokio::test]
async fn resolved_or_completed_while_held_never_asks_after_lease_installation() {
    for completed in [false, true] {
        let mut rig = Rig::new();
        let opening = rig.open(true);
        let mut peer = rig.accept().await;
        peer.resume_with_request(command()).await;
        peer.history(vec![active()], vec![]).await;
        let OpeningFact::Restored { run, .. } = opening.await.unwrap() else {
            panic!("restore failed")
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
        peer.fence().await;
        peer.send(if completed {
            completion()
        } else {
            json!({"method":"serverRequest/resolved","params":{"threadId":thread(),"requestId":0}})
        })
        .await;
        peer.fence().await;
        if !completed {
            rig.observe_turn();
        }
        rig.clock
            .advance(std::time::Duration::from_secs(5))
            .unwrap();
        peer.fence().await;
        assert!(rig.admitted.try_recv().is_err() && rig.ended.try_recv().is_err());
        rig.finish().await;
    }
}

#[tokio::test]
async fn child_death_during_backoff_reaches_the_owner_and_ends_the_wait() {
    let mut rig = Rig::new();
    let mut peer = rig.create().await;
    let primary = rig.offer(1, false);
    peer.answer("turn/start", json!({"turn":active()})).await;
    peer.send(command()).await;
    let original = rig.admitted.recv().await.unwrap().waiting_request().clone();
    drop(peer);
    rig.lose_child_during_backoff().await;
    assert_eq!(
        rig.ended.try_recv().unwrap().into_parts(),
        (original, MacWaitCause::AgentConnectionLost)
    );
    assert!(matches!(
        primary.await.unwrap(),
        WorkReply::Dispatch(DispatchResult::PromptFinished {
            outcome: WireOutcome::Unknown,
            ..
        })
    ));
    assert!(rig.observations.try_recv().is_err());
    rig.finish().await;
}

#[tokio::test]
async fn a_late_lease_for_a_completed_turn_cannot_admit_the_next_turns_request() {
    let mut rig = Rig::new();
    let mut peer = rig.create().await;
    peer.send(json!({"method":"turn/started","params":{"threadId":thread(),"turn":active()}}))
        .await;
    peer.send(completion()).await;
    for expected in [ObservedRunActivity::Running, ObservedRunActivity::Idle] {
        assert!(matches!(
            rig.observations.recv().await,
            Some(LifecycleFact::ObservedActivity { activity, .. }) if activity == expected
        ));
    }
    // The owner handles the first Running only after the reader has published Idle.
    rig.observe_turn();

    let next_native = id(11).to_string();
    let mut next = active();
    next["id"] = json!(next_native);
    peer.send(json!({"method":"turn/started","params":{"threadId":thread(),"turn":next}}))
        .await;
    assert!(matches!(
        rig.observations.recv().await,
        Some(LifecycleFact::ObservedActivity {
            activity: ObservedRunActivity::Running,
            ..
        })
    ));
    let mut request = command();
    request["params"]["turnId"] = json!(next_native);
    peer.send(request).await;
    peer.fence().await;
    assert!(
        rig.admitted.try_recv().is_err(),
        "the first lease admitted the second turn"
    );

    rig.binding.set_scope(TurnMembership::End {
        run: generation(),
        turn: turn(),
    });
    rig.observe_as(TurnId(id(10)));
    let ask = rig.admitted.recv().await.unwrap();
    rig.approve(ask.waiting_request().clone());
    assert_eq!(
        peer.receive().await,
        json!({"id":0,"result":{"decision":"accept"}})
    );
    rig.finish().await;
}

#[tokio::test]
async fn held_requests_are_bounded_and_resolutions_free_capacity() {
    let mut rig = Rig::new();
    let opening = rig.open(true);
    let mut peer = rig.accept().await;
    peer.resume().await;
    peer.history(vec![active()], vec![]).await;
    let OpeningFact::Restored { run, .. } = opening.await.unwrap() else {
        panic!("restore failed")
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
    let mut request = command();
    for id in 0..=512 {
        request["id"] = json!(id);
        peer.send(request.clone()).await;
    }
    assert_eq!(
        peer.receive().await,
        json!({"id":512,"result":{"decision":"decline"}})
    );
    let Some(LifecycleFact::StreamFlush { observations, .. }) = rig.observations.recv().await
    else {
        panic!("missing capacity notice")
    };
    let [
        SessionObservation::Item(TypedItemFact::Drafted {
            body: DraftItemBody::Session(SessionBody::Notice { text }),
            ..
        }),
    ] = observations.as_slice()
    else {
        panic!("expected a single decline notice, got {observations:?}")
    };
    assert_eq!(
        text,
        "Codex request declined because approval capacity is full."
    );
    assert!(rig.admitted.try_recv().is_err());
    for id in 0..512 {
        peer.send(json!({"method":"serverRequest/resolved","params":{"threadId":thread(),"requestId":id}})).await;
    }
    request["id"] = json!(513);
    peer.send(request).await;
    peer.fence().await;
    rig.observe_turn();
    let only = rig.admitted.recv().await.unwrap().waiting_request().clone();
    rig.approve(only.clone());
    assert_eq!(
        peer.receive().await,
        json!({"id":513,"result":{"decision":"accept"}})
    );
    peer.send(completion()).await;
    peer.fence().await;
    assert_eq!(rig.ended.try_recv().unwrap().into_parts().0, only);
    assert!(rig.admitted.try_recv().is_err() && rig.ended.try_recv().is_err());
    rig.finish().await;
}

#[tokio::test]
async fn cancelled_creation_drops_the_claim_before_activation_without_settling_it() {
    let mut rig = Rig::new();
    let opening = rig.open(false);
    let mut peer = rig.accept().await;
    peer.read("thread/start").await;
    assert_eq!(rig.claim_counts(), (0, 0));
    rig.binding.retire(generation());
    assert!(opening.await.is_err());
    assert_eq!(rig.claim_counts(), (0, 1));
    rig.finish().await;
}
