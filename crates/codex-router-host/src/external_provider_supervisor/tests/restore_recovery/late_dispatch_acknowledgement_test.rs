#[tokio::test(flavor = "current_thread")]
async fn late_dispatch_acknowledgement_returns_known_unsent_before_releasing_the_commit() {
    let rig = RestoreRig::new();
    rig.seed_session().await;
    let host = rig.open_host("restored-in-auto").await;
    let operation = OperationId::generate();
    let PreparedOperation::Admitted { live, .. } = host
        .prepare_operation_for_test(
            host.admission_deadline_for_test(),
            operation.clone(),
            ProviderOperationKind::ConversationLoad,
            binding(),
            Some(&rig.target),
        )
        .await
        .expect("prepared restore")
    else {
        panic!("restore must be newly admitted");
    };
    let mut commit = host
        .services
        .fixture_store
        .lock()
        .await
        .pause_next_admission_after_commit_for_test();
    let request = rig.load_request(operation.clone());
    let record = Box::new(provider_session_record(
        None,
        request.target,
        request.working_directory,
        request.requested_policy,
        request.requested_by,
        request.approver,
        switchboard_session_store_contracts::ProviderSessionResumeInputs::default(),
        host.controller.test_state().now_ms(),
    ));
    let handoff = host.run_operation_for_handoff(
        operation.clone(),
        live,
        crate::external_provider_supervisor::provider_owner_operations::restore(
            &host,
            operation.clone(),
            record,
            provider_session_machines::session_lifecycle_machine::RestoreVia::Load,
            None,
        ),
    );
    tokio::pin!(handoff);
    tokio::select! {
        () = commit.reached() => {}
        () = &mut handoff => panic!("mark completed before the acknowledgement was held"),
    }
    rig.clock.advance(Duration::from_secs(10)).expect("reach L");
    assert!(futures_util::poll!(&mut handoff).is_pending());
    let mut wait = host.wait(wait_request(operation.clone()));
    let Poll::Ready(Err(failure)) = futures_util::poll!(&mut wait) else {
        panic!("dispatch mark must answer known unsent at L with acknowledgement still held");
    };
    assert_eq!(failure.stage, ConversationOperationFailureStage::Dispatch);
    assert_eq!(failure.effect, ProviderOperationEffect::None);
    assert_eq!(
        String::from(failure.message),
        "the store didn't respond in time, so nothing was sent"
    );
    assert!(host.owner_session_snapshot(&rig.target).is_none());
    let reuse = host.prepare_operation_for_test(
        host.admission_deadline_for_test(),
        operation.clone(),
        ProviderOperationKind::ConversationLoad,
        binding(),
        Some(&rig.target),
    );
    tokio::pin!(reuse);
    assert!(futures_util::poll!(&mut reuse).is_pending());
    commit.release();
    let ((), reused) = tokio::join!(handoff, reuse);
    let PreparedOperation::Existing(reused) = reused.expect("reuse waits for the late writer")
    else {
        panic!("reuse must see the original operation");
    };
    assert_eq!(reused.stage, ProviderOperationStage::Terminal);
    assert_eq!(reused.effect, ProviderOperationEffect::None);

    let row = rig
        .store()
        .await
        .inspect(&operation)
        .await
        .expect("read durable row")
        .expect("marked operation");
    assert_eq!(row.stage, ProviderOperationStage::Terminal);
    assert_eq!(row.effect, ProviderOperationEffect::None);
    assert_eq!(
        row.reconciliation_state,
        ProviderReconciliationState::Confirmed
    );
    assert!(host.owner_session_snapshot(&rig.target).is_none());
    assert!(!rig.root.path().join("wire.json").exists());
    host.shutdown().await.expect("fixture shutdown");
}
