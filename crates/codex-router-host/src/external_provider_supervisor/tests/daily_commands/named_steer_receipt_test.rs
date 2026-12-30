use super::*;

#[tokio::test]
async fn named_steer_is_refused_without_replacement_when_the_harness_requires_a_prompt() {
    let rig = managed_notice_fixture(
        Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH)),
        NoticeScript::OrdinarySteer(SteerPeerAction::PromptRequiredRefused),
        collaboration_protocol::ProviderKind::ClaudeCode,
    )
    .await;
    let listener = tokio::net::UnixListener::bind(rig.receipt.with_extension("steer.sock"))
        .expect("foreground release socket");
    let foreground = take_foreground(&rig).await;
    let owner = rig
        .supervisor
        .session_owner_for(&rig.target)
        .expect("session owner");
    let request = request(&rig, STEER);
    let operation = request.operation_id.clone();

    rig.supervisor
        .prompt_contents(request)
        .await
        .expect("named steer admitted while running");
    let answer = wait_for_fixture_operation(&rig, operation).await;
    let observed_turn = owner.snapshots().borrow().turn;
    let (peer, _) = listener
        .accept()
        .await
        .expect("peer awaiting foreground release");
    drop(peer);
    let ending = owner
        .snapshots()
        .wait_for(|snapshot| {
            snapshot.turn == SessionTurn::Idle
                && snapshot
                    .last_live_turn
                    .as_ref()
                    .is_some_and(|ended| ended.turn == foreground)
        })
        .await
        .expect("foreground ends after its release")
        .last_live_turn
        .clone();

    rig.supervisor.shutdown().await.expect("fixture shutdown");
    assert_eq!(observed_turn, SessionTurn::Running { turn: foreground });
    assert!(
        matches!(ending, Some(ended) if matches!(ended.outcome, session_event_model::TurnOutcome::Ended {
            stop_reason: session_event_model::StopReason::EndTurn, ..
        }))
    );
    assert_named_steer_refusal(answer);
    assert_one_request(
        &rig.receipt.with_extension("ordinary-steer"),
        "_session/steering",
    );
    assert!(!rig.receipt.exists(), "the peer saw unexpected traffic");
}

#[tokio::test]
async fn named_steer_is_refused_when_the_turn_ends_before_its_mark_returns() {
    let rig = managed_notice_fixture(
        Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH)),
        NoticeScript::OrdinarySteer(SteerPeerAction::EndBeforeMarkReceipt),
        collaboration_protocol::ProviderKind::ClaudeCode,
    )
    .await;
    let listener = tokio::net::UnixListener::bind(rig.receipt.with_extension("steer.sock"))
        .expect("foreground release socket");
    take_foreground(&rig).await;
    let request = request(&rig, STEER);
    let operation = request.operation_id.clone();
    let (saved, release) = rig
        .supervisor
        .pause_steer_mark_receipt_for_test(&rig.target, operation.clone());
    let supervisor = Arc::clone(&rig.supervisor);
    let admitted = tokio::spawn(async move { supervisor.prompt_contents(request).await });
    let (peer, _) = listener
        .accept()
        .await
        .expect("peer waiting to end the foreground");

    saved.await.expect("steer mark saved before release");
    drop(peer);
    let owner = rig
        .supervisor
        .session_owner_for(&rig.target)
        .expect("session owner");
    owner
        .snapshots()
        .wait_for(|snapshot| snapshot.turn == SessionTurn::Idle)
        .await
        .expect("foreground ended before the mark returned");
    release.send(()).expect("return the saved mark");
    admitted
        .await
        .expect("submission task")
        .expect("started with a running turn");
    let answer = wait_for_fixture_operation(&rig, operation).await;

    rig.supervisor.shutdown().await.expect("fixture shutdown");
    assert_named_steer_refusal(answer);
    assert!(!rig.receipt.exists(), "the peer saw unexpected traffic");
}

#[tokio::test]
async fn named_steer_reports_stale_generation_after_its_marked_run_is_replaced() {
    use collaboration_protocol::{ConversationOperationFailureKind, ProviderOperationEffect};
    use provider_session_machines::{
        session_lifecycle_machine::SessionLifecycle,
        session_owner::{
            OwnerEvent, OwnerInput, RestoreDisposition, RevokeReason, SessionOwnerReply,
        },
    };

    let rig = managed_notice_fixture(
        Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH)),
        NoticeScript::OrdinarySteer(SteerPeerAction::ReplaceRunBeforeMarkReceipt),
        collaboration_protocol::ProviderKind::ClaudeCode,
    )
    .await;
    let listener = tokio::net::UnixListener::bind(rig.receipt.with_extension("steer.sock"))
        .expect("foreground release socket");
    let foreground = take_foreground(&rig).await;
    let owner = rig
        .supervisor
        .session_owner_for(&rig.target)
        .expect("session owner");
    let SessionLifecycle::Live { generation: old } = owner.snapshots().borrow().lifecycle else {
        panic!("foreground starts on a live run");
    };
    let request = request(&rig, STEER);
    let operation = request.operation_id.clone();
    let (saved, release_mark) = rig
        .supervisor
        .pause_steer_mark_receipt_for_test(&rig.target, operation.clone());
    let supervisor = rig.supervisor.clone();
    let pending = tokio::spawn(async move { supervisor.prompt_contents(request).await });
    let (peer, _) = listener
        .accept()
        .await
        .expect("peer waits to end the foreground");
    saved.await.expect("old steer mark saved");
    drop(peer);
    owner
        .snapshots()
        .wait_for(|snapshot| snapshot.turn == SessionTurn::Idle)
        .await
        .expect("foreground ended");

    // Losing the run leaves the saved session open for delivery to restore
    // while the old steer's mark receipt is still paused.
    owner
        .report_event(OwnerEvent::RunLost(old))
        .expect("report the loss of the marked run");
    owner
        .snapshots()
        .wait_for(|snapshot| snapshot.lifecycle == SessionLifecycle::NotLoaded { last: old })
        .await
        .expect("the marked run retired");
    let restored = owner
        .restore_for_delivery(uuid::Uuid::now_v7())
        .await
        .expect("delivery recovery made a new run");
    assert!(matches!(
        restored.reply, SessionOwnerReply::RestoreFinished(result)
            if matches!(result.disposition, RestoreDisposition::Restored { .. })
    ));
    let SessionLifecycle::Live {
        generation: replacement,
    } = owner.snapshots().borrow().lifecycle
    else {
        panic!("reload must establish a live run");
    };
    assert_ne!(old, replacement);

    release_mark
        .send(())
        .expect("return the old mark after replacement");
    pending
        .await
        .expect("steer admission task")
        .expect("steer admitted on the old run");
    let answer = wait_for_fixture_operation(&rig, operation).await;
    let runtime =
        crate::provider_test_support::fixture_runtime_for(&rig.supervisor, &rig.target.endpoint)
            .expect("fixture runtime");
    let legacy_id = OperationId::generate();
    let legacy = crate::external_provider_supervisor::provider_owner_prompt::retained_prompt(
        runtime.as_ref(),
        legacy_id.clone(),
        rig.target.clone(),
        crate::session_owner_calls::OwnedSettlement {
            settings: None,
            reply: SessionOwnerReply::InputUnsent {
                input: OwnerInput {
                    generation: old,
                    operation: uuid::Uuid::parse_str(legacy_id.as_str()).expect("operation UUID"),
                    input: InputId::generate(),
                    turn: foreground,
                },
                reason: RevokeReason::RunReplaced,
            },
            saved: true,
            turn_approver: None,
        },
    );
    rig.supervisor.shutdown().await.expect("fixture shutdown");

    let failure = answer.expect_err("old named steer refused");
    assert_eq!(
        failure.kind,
        ConversationOperationFailureKind::StaleGeneration
    );
    assert_eq!(failure.effect, ProviderOperationEffect::None);
    assert!(
        matches!(legacy, crate::external_provider_supervisor::ProviderOperationCompletion::Owned { result: Err(failure), .. }
        if failure.kind == ConversationOperationFailureKind::Unavailable && failure.effect == ProviderOperationEffect::None)
    );
    assert!(
        !rig.receipt.exists(),
        "no steer or prompt escapes on the replaced run"
    );
}
