//! Race pins for the opening, request and retirement boundaries.
use super::{
    fixture::{id, receipt},
    wire_fixture::*,
};
use serde_json::json;
use switchboard_approval_ports::MacWaitCause;
use switchboard_harness_contracts::{
    ActivationSetup, CloseAttempt, CloseFact, DispatchResult, LifecycleFact, ObservedRunActivity,
    OpeningFact, ReplayCompleteness, RestoredOpening, RunAttempt, WireOutcome, WorkReply,
};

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
    peer.resume().await;
    peer.send(command()).await;
    peer.history(vec![active()], vec![]).await;
    let OpeningFact::Restored { run, .. } = opening.await.unwrap() else {
        panic!("no restore")
    };
    rig.activate(&mut peer, ActivationSetup::Restored(run))
        .await;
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
async fn row_limit_returns_a_counted_prefix_across_pages() {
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
        let rows=(0..11).map(|n|json!({"turnId":"prior","item":{"type":"agentMessage","id":format!("item-{}",page*11+n),"text":"x"}})).collect::<Vec<_>>();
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
    // 4,103 items, with one header sharing the 4,096-row budget.
    assert!(
        matches!(replay,ReplayCompleteness::Incomplete{skipped_updates} if skipped_updates.get()==8)
    );
    let Some(LifecycleFact::Replay { history, .. }) = rig.observations.recv().await else {
        panic!("no history")
    };
    assert_eq!(history.len(), 2 * 4095);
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
