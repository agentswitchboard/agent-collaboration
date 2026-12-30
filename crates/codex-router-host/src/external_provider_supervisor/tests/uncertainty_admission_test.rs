use super::*;

#[tokio::test]
async fn previous_generation_uncertainty_allows_admission() {
    for targetless in [false, true] {
        assert_uncertainty_admission(targetless, true).await;
    }
}

#[tokio::test]
async fn current_generation_uncertainty_names_all_blocking_operations() {
    for targetless in [false, true] {
        assert_uncertainty_admission(targetless, false).await;
    }
}

async fn assert_uncertainty_admission(targetless: bool, previous_generation: bool) {
    // Arrange: genuine stored terminal Unknown operations, not fabricated outcomes.
    let root = tempfile::tempdir().unwrap();
    let runtime = ExternalProviderRuntime::initialize(
        create_fixture(),
        std::sync::Arc::new(acp_provider_adapters::StandardAcpBehavior),
        crate::external_provider_runtime::acp_scripted_fixture::manual_clock(),
    )
    .await
    .unwrap();
    let mut store = ProviderOperationStore::open(&root.path().join("operations.sqlite"))
        .await
        .unwrap();
    let target = SessionRef {
        endpoint: endpoint(),
        session_id: SessionId::try_from("uncertain-session".to_owned()).unwrap(),
    };
    let mut unknown_rows = Vec::new();
    for _ in 0..2 {
        let operation_id = OperationId::generate();
        store
            .admit(ProviderOperationAdmission {
                operation_id: operation_id.clone(),
                operation_kind: ProviderOperationKind::ConversationPrompt,
                binding: ConversationBindingIdentity::ExternalProvider { binding: binding() },
                admitted_at_ms: 1,
            })
            .await
            .unwrap();
        store
            .mark_may_have_dispatched(&operation_id, 2)
            .await
            .unwrap();
        if !targetless {
            store
                .record_target(&operation_id, &target, 3)
                .await
                .unwrap();
        }
        store
            .record_terminal(
                &operation_id,
                ProviderOperationEffect::Unknown,
                ProviderReconciliationState::Unresolved,
                None,
                4,
            )
            .await
            .unwrap();
        unknown_rows.push(store.inspect(&operation_id).await.unwrap().unwrap());
    }
    let store = Arc::new(Mutex::new(store));
    let mut live_binding = binding();
    if previous_generation {
        live_binding.generation.generation = GenerationNumber::try_from(2).unwrap();
    }
    let backend = ExternalProviderSupervisor::new(
        vec![runtime.into_binding(live_binding.clone())],
        Arc::clone(&store),
        crate::external_provider_runtime::acp_scripted_fixture::manual_clock(),
    )
    .unwrap();
    let requested_id = OperationId::generate();

    // Act: exercise the owning admission boundary with the actual live identity.
    let admitted = backend
        .prepare_operation_for_test(
            backend.admission_deadline_for_test(),
            requested_id.clone(),
            ProviderOperationKind::ConversationPrompt,
            live_binding,
            Some(&target),
        )
        .await;
    let mut blocking_reason = None;
    let accepted = match admitted {
        Ok(PreparedOperation::Admitted { live, .. }) => {
            // This fixture tests admission only, so settle its unstarted local task.
            live.finish_write(CustodyEnd::NoWrite);
            *live.result.lock().await = Some(Err(unavailable_failure(requested_id.clone(), None)));
            true
        }
        Err(failure) => {
            if !previous_generation {
                assert_eq!(failure.kind, ConversationOperationFailureKind::Busy);
                blocking_reason = Some(String::from(failure.message));
            }
            false
        }
        Ok(PreparedOperation::Existing(_)) => panic!("fresh operation unexpectedly existed"),
    };

    // Assert: generation controls admission, never rewrites historical uncertainty.
    for row in &unknown_rows {
        assert_eq!(
            store.lock().await.inspect(&row.operation_id).await.unwrap(),
            Some(row.clone())
        );
    }
    backend.shutdown().await.unwrap();
    if !previous_generation {
        let reason = blocking_reason.expect("current generation refusal reason");
        for row in &unknown_rows {
            assert!(
                reason.contains(row.operation_id.as_str()),
                "Busy reason omitted the blocking operation: {reason}"
            );
        }
    }
    assert_eq!(
        accepted, previous_generation,
        "earlier generations must not block; current generation must block"
    );
}

#[tokio::test]
async fn unreadable_unknown_blocks_only_its_own_session() {
    use sqlx::Connection as _;
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("operations.sqlite");
    let runtime = ExternalProviderRuntime::initialize(
        create_fixture(),
        Arc::new(acp_provider_adapters::StandardAcpBehavior),
        crate::external_provider_runtime::acp_scripted_fixture::manual_clock(),
    )
    .await
    .unwrap();
    let mut store = ProviderOperationStore::open(&path).await.unwrap();
    let target = SessionRef {
        endpoint: endpoint(),
        session_id: SessionId::try_from("blocked".to_owned()).unwrap(),
    };
    let id = OperationId::generate();
    store
        .admit_with_target(
            ProviderOperationAdmission {
                operation_id: id.clone(),
                operation_kind: ProviderOperationKind::ConversationPrompt,
                binding: ConversationBindingIdentity::ExternalProvider { binding: binding() },
                admitted_at_ms: 1,
            },
            Some(&target),
            Some(2),
            None,
            || true,
        )
        .await
        .unwrap()
        .unwrap();
    let healthy = OperationId::generate();
    store
        .admit(ProviderOperationAdmission {
            operation_id: healthy.clone(),
            operation_kind: ProviderOperationKind::ConversationPrompt,
            binding: ConversationBindingIdentity::ExternalProvider { binding: binding() },
            admitted_at_ms: 3,
        })
        .await
        .unwrap();
    store.close().await.unwrap();
    let mut damage = sqlx::SqliteConnection::connect_with(
        &sqlx::sqlite::SqliteConnectOptions::new().filename(&path),
    )
    .await
    .unwrap();
    sqlx::query("UPDATE provider_operations SET stage='broken' WHERE operation_id=?")
        .bind(id.as_str())
        .execute(&mut damage)
        .await
        .unwrap();
    damage.close().await.unwrap();
    let mut store = ProviderOperationStore::open(&path).await.unwrap();
    assert_eq!(
        store.inspect(&healthy).await.unwrap().unwrap().operation_id,
        healthy
    );
    let backend = ExternalProviderSupervisor::new(
        vec![runtime.into_binding(binding())],
        Arc::new(Mutex::new(store)),
        crate::external_provider_runtime::acp_scripted_fixture::manual_clock(),
    )
    .unwrap();
    let other = SessionRef {
        endpoint: endpoint(),
        session_id: SessionId::try_from("unrelated".to_owned()).unwrap(),
    };
    for session in [&target, &other] {
        let requested = OperationId::generate();
        let admission = backend
            .prepare_operation_for_test(
                backend.admission_deadline_for_test(),
                requested.clone(),
                ProviderOperationKind::ConversationPrompt,
                binding(),
                Some(session),
            )
            .await;
        match admission {
            Err(failure) if session == &target => {
                assert_eq!(failure.kind, ConversationOperationFailureKind::Busy);
                assert!(String::from(failure.message).contains(id.as_str()));
            }
            Ok(PreparedOperation::Admitted { live, .. }) if session == &other => {
                live.finish_write(CustodyEnd::NoWrite);
                *live.result.lock().await = Some(Err(unavailable_failure(requested, None)));
            }
            _ => panic!("admission escaped the damaged session boundary"),
        }
    }
    backend.shutdown().await.unwrap();
}

#[tokio::test]
async fn damaged_unknown_creates_do_not_prevent_healthy_prompt_admission_after_restart() {
    for (broken_binding, target_endpoint, target_session) in [
        (true, None, None),
        (true, Some("cursor-local"), Some("healthy")),
        (false, None, Some("partial")),
        (false, Some("claude-local"), Some("healthy")),
    ] {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("operations.sqlite");
        let mut store = ProviderOperationStore::open(&path).await.unwrap();
        let record = switchboard_session_store::write_fixture::seed_damaged_create(
            &mut store,
            &binding(),
            broken_binding,
            target_endpoint,
            target_session,
        )
        .await;
        let target = record.target;
        store.close().await.unwrap();

        let mut reopened = ProviderOperationStore::open(&path).await.unwrap();
        assert_eq!(
            reopened
                .session_record(&target)
                .await
                .unwrap()
                .unwrap()
                .target,
            target
        );
        let runtime = ExternalProviderRuntime::initialize(
            create_fixture(),
            Arc::new(acp_provider_adapters::StandardAcpBehavior),
            crate::external_provider_runtime::acp_scripted_fixture::manual_clock(),
        )
        .await
        .unwrap();
        let backend = ExternalProviderSupervisor::new(
            vec![runtime.into_binding(binding())],
            Arc::new(Mutex::new(reopened)),
            crate::external_provider_runtime::acp_scripted_fixture::manual_clock(),
        )
        .unwrap();
        let requested = OperationId::generate();
        let admission = backend
            .prepare_operation_for_test(
                backend.admission_deadline_for_test(),
                requested.clone(),
                ProviderOperationKind::ConversationPrompt,
                binding(),
                Some(&target),
            )
            .await;
        let Ok(PreparedOperation::Admitted { live, .. }) = admission else {
            panic!(
                "damaged create prevented admission: {broken_binding} {target_endpoint:?} {target_session:?}"
            );
        };
        live.finish_write(CustodyEnd::NoWrite);
        *live.result.lock().await = Some(Err(unavailable_failure(requested, None)));
        backend.shutdown().await.unwrap();
    }
}
