//! Public session operations when the pinned runtime is gone.
use codex_router_antigravity_pool::profile_lock::lock_file;
use collaboration_contracts::ProviderConversationBackend;
use collaboration_protocol::{
    ConversationAdmissionState, ConversationCancelRequest, ConversationCloseRequest,
    ConversationOperationFailureKind, ConversationOperationFailureStage,
    ConversationOperationSettlement, OperationId, ProviderIdentity, ProviderSessionInspectRequest,
    ProviderSessionState, SessionRef,
};
use std::{fs::TryLockError, sync::Arc};

fn actor() -> ProviderIdentity {
    serde_json::from_value(serde_json::json!({"humanId":"mock-owner"})).expect("fixture owner")
}

fn cancel_request(target: &SessionRef, prompt: OperationId) -> ConversationCancelRequest {
    ConversationCancelRequest {
        operation_id: OperationId::generate(),
        target_operation_id: prompt,
        target: target.clone(),
        generation: None,
        requested_by: actor(),
        approver: actor(),
    }
}

#[tokio::test]
async fn inspect_reads_the_persisted_session_and_endpoint_setup_after_exit() {
    let (_root, mut history) = start_history!(2, false);
    let target = history.create().await;
    let account = history.pins[&target];
    let index = history
        .accounts
        .iter()
        .position(|id| *id == account)
        .unwrap();
    let loaded = history.target(index);
    history.load(&loaded).await;
    history.host.remember_requested_mode(&loaded, "auto");
    let extra = history.root.join("extra");
    std::fs::create_dir(&extra).unwrap();
    history.host.set_work_roots(vec![extra.clone()]);
    history.exit(account).await;
    assert_eq!(
        history.host.inspected_mode(&loaded).await.as_deref(),
        Some("auto")
    );

    let result = history
        .host
        .supervisor
        .inspect_session(ProviderSessionInspectRequest {
            target: target.clone(),
        })
        .await
        .unwrap();
    assert_eq!(result.target, target);
    assert_eq!(result.state, ProviderSessionState::Unloaded);
    assert_eq!(result.requested_mode.as_deref(), Some("auto"));
    for root in [&history.root, &extra] {
        assert!(
            result
                .work_roots
                .contains(&root.canonicalize().unwrap().display().to_string())
        );
    }
    assert_eq!(result.capabilities, Default::default());
    history.host.shutdown().await;
}

#[tokio::test]
async fn cancel_replay_returns_the_original_operation_after_exit() {
    let (_root, mut history) = start_history!(2, false);
    let target = history.target(0);
    history.load(&target).await;
    let prompt = history.prompt(&target, true).await;
    let supervisor = history.host.supervisor.clone();
    let mut request = cancel_request(&target, prompt);
    request.generation = Some(supervisor.binding(&target.endpoint).unwrap().generation);
    let admitted = supervisor.cancel(request.clone()).await.unwrap();
    assert_eq!(admitted.admission, ConversationAdmissionState::Admitted);
    assert!(matches!(
        history.settled(request.operation_id.clone()).await,
        ConversationOperationSettlement::CancelRequested { .. }
    ));
    history.host.release_turn(&target);
    super::drain(&supervisor).await;
    let recorded = supervisor
        .lookup_existing(request.operation_id.clone())
        .await
        .unwrap()
        .unwrap();
    history.exit(history.accounts[0]).await;

    let replay = supervisor.cancel(request).await.unwrap();
    assert_eq!(replay.admission, ConversationAdmissionState::Existing);
    assert_eq!(
        serde_json::to_value(replay.operation).unwrap(),
        serde_json::to_value(recorded).unwrap()
    );
    history.host.shutdown().await;
}

#[tokio::test]
async fn fresh_cancel_and_close_report_unavailable_for_retired_account() {
    let (_root, mut history) = start_history!(2, false);
    let target = history.target(0);
    history.load(&target).await;
    history.exit(history.accounts[0]).await;
    let supervisor = &history.host.supervisor;
    let cancel = supervisor
        .cancel(cancel_request(&target, OperationId::generate()))
        .await;
    let close = supervisor
        .close(ConversationCloseRequest {
            operation_id: OperationId::generate(),
            target: target.clone(),
            generation: None,
            requested_by: actor(),
            approver: actor(),
        })
        .await;
    for failure in [cancel.unwrap_err(), close.unwrap_err()] {
        assert_eq!(failure.kind, ConversationOperationFailureKind::Unavailable);
        assert_eq!(failure.stage, ConversationOperationFailureStage::Binding);
        assert_eq!(failure.target.as_ref(), Some(&target));
    }
    assert!(!history.pool.is_endpoint_retired());
    history.host.shutdown().await;
}

#[tokio::test]
async fn new_session_can_revive_an_unpinned_account_only_while_a_peer_is_live() {
    use collaboration_protocol::{ConversationPromptRequest, MessageDelivery};
    use router_clock::RuntimeClock;
    let (_root, mut history) = start_history!(2, true, 1);
    let account = history.accounts[1];
    assert!(!history.pins.values().any(|id| *id == account));
    assert!(history.pool.runtime_retired(account));
    history
        .pool
        .observe_fixture_refusal(
            history.accounts[0],
            &super::sid(&history.target(0)),
            history.clock.utc_now() + chrono::TimeDelta::hours(1),
        )
        .unwrap();
    let supervisor = history.host.supervisor.clone();
    assert!(supervisor.create(history.create_request()).await.is_err());
    history.reauth(account).await;
    let revision = history.pool.dispatch_lease(account).await.unwrap().revision;
    assert!(revision > history.pool.account(account).unwrap().fence.revision);

    let pinned = history.create().await;
    assert_eq!(history.pool.pin(&super::sid(&pinned)).unwrap(), account);
    assert_eq!(history.pool.passive_live_door(account).unwrap().0, revision);
    history.exit(account).await;
    history.exit(history.accounts[0]).await;
    assert!(history.pool.is_endpoint_retired());
    history.reauth(account).await;
    assert!(history.pool.dispatch_lease(account).await.unwrap().revision > revision);
    let starts = history.host.spawn_count();
    let create = supervisor
        .create(history.create_request())
        .await
        .unwrap_err();
    let prompt = supervisor
        .prompt(ConversationPromptRequest {
            operation_id: OperationId::generate(),
            input_id: None,
            target: pinned,
            generation: None,
            requested_by: actor(),
            approver: actor(),
            prompt: serde_json::from_value(
                serde_json::json!({"kind":"humanUser","text":"after exit"}),
            )
            .unwrap(),
            delivery: MessageDelivery::Auto,
        })
        .await
        .unwrap_err();
    for failure in [create, prompt] {
        assert_eq!(failure.kind, ConversationOperationFailureKind::Unavailable);
        assert_eq!(
            String::from(failure.message),
            "Antigravity endpoint retired; restart the Host to relaunch it"
        );
    }
    assert_eq!(history.host.spawn_count(), starts);
    history.host.shutdown().await;
}

#[tokio::test]
async fn caller_drop_during_paused_replacement_keeps_lease_and_finishes() {
    let (_root, mut history) = start_history!(2, false);
    let target = history.target(0);
    let account = history.accounts[0];
    let run = history.load(&target).await;
    history.reauth(account).await;

    let started = history.host.pause_next_child_start();
    let mut caller = Box::pin(history.host.fence_dispatch(&target));
    let child = tokio::select! {
        started = started => started.expect("replacement reached the start barrier"),
        _ = &mut caller => panic!("dispatch finished before the child could start"),
    };
    drop(caller);
    assert_eq!(child.account, account);
    let exclusive = lock_file(&history.root, account).expect("reauth profile lock");
    assert!(
        matches!(exclusive.try_lock(), Err(TryLockError::WouldBlock)),
        "M13: dropped caller must not free the profile for reauth"
    );
    history.assert_passive(&target, run).await;

    child.release.send(()).expect("release child start");
    assert!(history.host.fence_dispatch(&target).await);
    assert_eq!(
        history
            .pool
            .passive_live_door(account)
            .expect("live after caller drop")
            .1,
        child.epoch
    );
    exclusive
        .try_lock()
        .expect("reauth can proceed after replacement completes");
    drop(exclusive);
    history.load(&target).await;
    history.prompt(&target, false).await;
    history.host.shutdown().await;
}

#[tokio::test]
async fn early_child_exit_during_paused_replacement_retires_instead_of_publishing_live() {
    let (_root, mut history) = start_history!(2, false);
    let target = history.target(0);
    let account = history.accounts[0];
    history.load(&target).await;
    history.reauth(account).await;
    let started = history.host.pause_next_child_start();
    let mut dispatcher = Box::pin(history.host.fence_dispatch(&target));
    let child = tokio::select! {
        started = started => started.expect("replacement reached the start barrier"),
        _ = &mut dispatcher => panic!("dispatch finished before the child could start"),
    };
    let pool = history.pool.clone();
    let epoch = child.epoch;
    let observed = Arc::new(std::sync::OnceLock::new());
    let at_publish = observed.clone();
    history
        .host
        .table()
        .set_pause_after_start_before_publish(Arc::new(move || {
            let _first = at_publish.set(pool.slot_state(account));
            Box::pin(async {})
        }));
    child.retirement.cancel();
    child.release.send(()).expect("release child start");
    assert!(!dispatcher.await, "M10: exited child cannot be published");
    assert!(
        matches!(observed.get().copied().flatten(),
            Some(codex_router_antigravity_pool::AccountSlotState::Replacing {
                next_door_epoch, next_door_exited: true, ..
            }) if next_door_epoch == epoch
        ),
        "the shared watcher must record the exit before publication"
    );
    assert!(matches!(history.pool.slot_state(account),
        Some(codex_router_antigravity_pool::AccountSlotState::Retired {
            last_door_epoch: Some(exited), ..
        }) if exited == epoch
    ));
    assert!(history.host.table().get(account).is_none());
    assert!(history.host.schedule_is_active(&target));
    history.host.shutdown().await;
}
