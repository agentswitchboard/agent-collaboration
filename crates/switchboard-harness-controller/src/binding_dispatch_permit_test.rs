use super::*;
use futures_util::FutureExt as _;
use hegel::generators as gs;

#[hegel::test(seed = Some(2911802), test_cases = 100)]
fn release_before_the_queue_waiter_polls_still_wakes_it(case: hegel::TestCase) {
    let binding = BindingUncertainty::default();
    let mut watcher = binding.subscribe_eligibility();
    let before = *watcher.borrow_and_update();
    for _ in 0..case.draw(gs::integers::<u8>().min_value(1).max_value(16)) {
        binding.eligibility_changed();
    }
    assert!(matches!(watcher.changed().now_or_never(), Some(Ok(()))));
    assert_ne!(*watcher.borrow_and_update(), before);
}

#[hegel::test(seed = Some(2912201), test_cases = 100)]
fn guarded_refresh_tracks_every_committed_blocker(case: hegel::TestCase) {
    let operation = OperationId::generate();
    let unrelated = OperationId::generate();
    let identity = ProviderBindingIdentity {
        endpoint: collaboration_protocol::EndpointRef {
            service_id: "0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89"
                .to_owned()
                .try_into()
                .unwrap(),
            endpoint_id: "cursor-local".to_owned().try_into().unwrap(),
        },
        binding_id: "test-binding".to_owned().try_into().unwrap(),
        runtime: collaboration_protocol::ProviderRuntimeIdentity {
            provider: collaboration_protocol::ProviderKind::Cursor,
            runtime_name: "cursor".to_owned().try_into().unwrap(),
            runtime_version: None,
        },
        transport: collaboration_protocol::ProviderTransport::StdioAcp,
        generation: collaboration_protocol::CodexGeneration {
            service_epoch: "1ff962c5-7fa3-4c18-a5ca-1bbe8db09e80"
                .to_owned()
                .try_into()
                .unwrap(),
            generation: 1.try_into().unwrap(),
        },
        capabilities: vec![collaboration_protocol::ProviderCapability {
            name: collaboration_protocol::ProviderCapabilityName::Create,
            status: collaboration_protocol::ProviderCapabilityStatus::Supported,
            evidence: collaboration_protocol::ProviderCapabilityEvidence::Advertised,
        }]
        .try_into()
        .unwrap(),
    };
    let target = SessionRef {
        endpoint: identity.endpoint.clone(),
        session_id: "same-session".to_owned().try_into().unwrap(),
    };
    let cell = BindingUncertainty::default();
    cell.identity.set(identity.clone()).unwrap();
    assert!(
        cell.outcomes
            .set(Mutex::new(BindingOutcomes::default()))
            .is_ok()
    );
    let outcomes = cell.outcomes.get().unwrap();
    lock(outcomes).record_unknown(unrelated.clone(), None, UnknownRecovery::Blocks);
    let mut row = ProviderOperationRecord {
        antigravity_account_id: None,
        operation_id: operation.clone(),
        operation_kind: ProviderOperationKind::ConversationPrompt,
        binding: ConversationBindingIdentity::ExternalProvider { binding: identity },
        target: Some(target.clone()),
        stage: ProviderOperationStage::Admitted,
        effect: ProviderOperationEffect::None,
        reconciliation_state: ProviderReconciliationState::Unresolved,
        admitted_at_ms: 0,
        dispatched_at_ms: None,
        terminal_at_ms: None,
        terminal_stop_reason: None,
        updated_at_ms: 0,
    };
    for _ in 0..case.draw(gs::integers::<u8>().min_value(1).max_value(20)) {
        let (stage, effect, reconciliation, blocks) =
            match case.draw(gs::integers::<u8>().max_value(4)) {
                0 => (
                    ProviderOperationStage::Admitted,
                    ProviderOperationEffect::None,
                    ProviderReconciliationState::Unresolved,
                    false,
                ),
                1 => (
                    ProviderOperationStage::MayHaveDispatched,
                    ProviderOperationEffect::Unknown,
                    ProviderReconciliationState::Unresolved,
                    true,
                ),
                2 => (
                    ProviderOperationStage::Terminal,
                    ProviderOperationEffect::Unknown,
                    ProviderReconciliationState::Unresolved,
                    true,
                ),
                3 => (
                    ProviderOperationStage::Terminal,
                    ProviderOperationEffect::None,
                    ProviderReconciliationState::Confirmed,
                    false,
                ),
                _ => (
                    ProviderOperationStage::Terminal,
                    ProviderOperationEffect::Unknown,
                    ProviderReconciliationState::NotReconcilable,
                    false,
                ),
            };
        row.stage = stage;
        row.effect = effect;
        row.reconciliation_state = reconciliation;
        row.target = case.draw(gs::booleans()).then_some(target.clone());
        cell.refresh_durable_row(&row, None);
        let outcomes = lock(outcomes);
        let same_session = outcomes.blockers(Some(&target), false);
        let binding_wide = outcomes.blockers(None, false);
        assert_eq!(same_session.contains(&operation), blocks);
        assert_eq!(
            binding_wide.contains(&operation),
            blocks && row.target.is_none()
        );
        assert!(same_session.contains(&unrelated));
    }
}

/// A create on a managed account stores no account in its row. Whatever happens to
/// that row, the create concerns its own account only, and a reconciled one stays
/// released however often it is reconciled again.
#[test]
fn an_uncertain_create_concerns_its_own_account_until_the_runtime_ends() {
    let labels = [
        "outcome unknown",
        "row unreadable",
        "reconciled",
        "reconciled again",
        "outcome known",
        "row names the older pool's account",
    ];
    let mut reach = std::collections::BTreeSet::new();
    hegel::Hegel::new(|case| {
        let account = Uuid::now_v7();
        let create = OperationId::generate();
        let of_older_pool = case.draw(gs::booleans());
        if of_older_pool {
            reach.insert("row names the older pool's account");
        }
        let cell = BindingUncertainty::default();
        assert!(
            cell.outcomes
                .set(Mutex::new(BindingOutcomes::default()))
                .is_ok()
        );
        let outcomes = cell.outcomes.get().unwrap();
        lock(outcomes).keep_create_account(create.clone(), account);
        let session: SessionRef = serde_json::from_value(serde_json::json!({
            "endpoint": {
                "serviceId": "0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89",
                "endpointId": "antigravity-local"
            },
            "sessionId": "another-session"
        }))
        .unwrap();
        let mut row = ProviderOperationRecord {
            antigravity_account_id: of_older_pool.then_some(account),
            operation_id: create.clone(),
            operation_kind: ProviderOperationKind::ConversationCreate,
            binding: ConversationBindingIdentity::ExternalProvider {
                binding: serde_json::from_value(serde_json::json!({
                    "endpoint": session.endpoint,
                    "bindingId": "fixture",
                    "runtime": {
                        "provider": "antigravity",
                        "runtimeName": "fixture",
                        "runtimeVersion": null
                    },
                    "transport": "stdioAcp",
                    "generation": {
                        "serviceEpoch": "1ff962c5-7fa3-4c18-a5ca-1bbe8db09e80",
                        "generation": 1
                    },
                    "capabilities": [{
                        "name": "create",
                        "status": "supported",
                        "evidence": "advertised"
                    }]
                }))
                .unwrap(),
            },
            target: None,
            stage: ProviderOperationStage::MayHaveDispatched,
            effect: ProviderOperationEffect::Unknown,
            reconciliation_state: ProviderReconciliationState::Unresolved,
            admitted_at_ms: 0,
            dispatched_at_ms: None,
            terminal_at_ms: None,
            terminal_stop_reason: None,
            updated_at_ms: 0,
        };
        let mut released = false;
        for _ in 0..case.draw(gs::integers::<u8>().min_value(1).max_value(12)) {
            let (observed, held) = match case.draw(gs::integers::<u8>().max_value(3)) {
                0 => {
                    reach.insert("outcome unknown");
                    row.stage = ProviderOperationStage::Terminal;
                    row.reconciliation_state = ProviderReconciliationState::Unresolved;
                    row.effect = ProviderOperationEffect::Unknown;
                    (Ok(Some(row.clone())), true)
                }
                1 => {
                    reach.insert("row unreadable");
                    (Err(SessionStoreError::InvalidRecord), true)
                }
                2 => {
                    reach.insert(if released {
                        "reconciled again"
                    } else {
                        "reconciled"
                    });
                    row.stage = ProviderOperationStage::Terminal;
                    row.reconciliation_state = ProviderReconciliationState::NotReconcilable;
                    row.effect = ProviderOperationEffect::Unknown;
                    (Ok(Some(row.clone())), false)
                }
                _ => {
                    reach.insert("outcome known");
                    row.stage = ProviderOperationStage::Terminal;
                    row.reconciliation_state = ProviderReconciliationState::Confirmed;
                    row.effect = ProviderOperationEffect::None;
                    (Ok(Some(row.clone())), false)
                }
            };
            released = !held;
            cell.preserve_residual(&create, None, observed);
            let outcomes = lock(outcomes);
            let blocks = |target, account| {
                !outcomes
                    .scoped_blockers(target, account, false, false)
                    .is_empty()
            };
            assert_eq!(blocks(None, Some(account)), held);
            assert!(!blocks(None, Some(Uuid::now_v7())));
            assert!(!blocks(Some(&session), None));
        }
    })
    .settings(hegel::Settings::new().seed(Some(2_912_202)))
    .run();
    assert_eq!(reach, labels.into());
}
