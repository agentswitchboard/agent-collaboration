//! Stop at each independent commit boundary and reopen the actual store.
use super::{OperationId, ReachTracker, Rig, SessionRef, gs};
use collaboration_protocol::{
    CodexGeneration, ConversationBindingIdentity, EndpointRef, ProviderBindingIdentity,
    ProviderCapabilities, ProviderCapability, ProviderCapabilityEvidence, ProviderCapabilityName,
    ProviderCapabilityStatus, ProviderKind, ProviderOperationEffect, ProviderOperationKind,
    ProviderOperationStage, ProviderReconciliationState, ProviderRequestedPolicy,
    ProviderRuntimeIdentity, ProviderTransport, RouterAccess,
};
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use switchboard_session_store::ProviderOperationStoreError;
use switchboard_session_store_contracts::{
    ProviderOperationAdmission, ProviderOperationAdmissionResult, ProviderRegistrationAttachment,
    ProviderRegistrationCreator, ProviderRegistrationLaunch, ProviderSessionBinding,
    ProviderSessionRecord, StoredHarness, StoredSessionKind,
};

fn binding() -> ProviderBindingIdentity {
    ProviderBindingIdentity {
        endpoint: EndpointRef {
            service_id: "019abcde-f001-7a23-8b45-6789abcdef20"
                .to_owned()
                .try_into()
                .unwrap(),
            endpoint_id: "antigravity-local".to_owned().try_into().unwrap(),
        },
        binding_id: "fixture-anti".to_owned().try_into().unwrap(),
        runtime: ProviderRuntimeIdentity {
            provider: ProviderKind::Antigravity,
            runtime_name: "fixture".to_owned().try_into().unwrap(),
            runtime_version: None,
        },
        transport: ProviderTransport::StdioAcp,
        generation: CodexGeneration {
            service_epoch: "019abcde-f001-7a23-8b45-6789abcdef21"
                .to_owned()
                .try_into()
                .unwrap(),
            generation: 1.try_into().unwrap(),
        },
        capabilities: ProviderCapabilities::try_from(vec![ProviderCapability {
            name: ProviderCapabilityName::Create,
            status: ProviderCapabilityStatus::Supported,
            evidence: ProviderCapabilityEvidence::Advertised,
        }])
        .unwrap(),
    }
}

async fn history(stage: u8, index: usize, target_recorded: bool) {
    let rig = Rig::new().await;
    let binding = binding();
    let id = OperationId::generate();
    let pin = rig.accounts[index];
    let admission = ProviderOperationAdmission {
        operation_id: id.clone(),
        operation_kind: ProviderOperationKind::ConversationCreate,
        binding: ConversationBindingIdentity::ExternalProvider {
            binding: binding.clone(),
        },
        admitted_at_ms: 10,
    };
    let mut store = rig.store().await;
    assert!(matches!(
        store
            .admit_with_target(admission.clone(), None, None, Some(pin), || true)
            .await
            .unwrap(),
        Some(ProviderOperationAdmissionResult::Admitted(_))
    ));
    let target = SessionRef {
        endpoint: binding.endpoint.clone(),
        session_id: "019abcde-f001-7a23-8b45-6789abcdef22"
            .to_owned()
            .try_into()
            .unwrap(),
    };
    if stage >= 2 {
        store.mark_may_have_dispatched(&id, 11).await.unwrap();
    }
    if stage >= 3 {
        let actor: collaboration_protocol::ProviderIdentity =
            serde_json::from_value(serde_json::json!({"humanId":"fixture-owner"})).unwrap();
        let mut record = ProviderSessionRecord {
            account_profile_id: None,
            desired_state: Default::default(),
            target: target.clone(),
            antigravity_account_id: Some(uuid::Uuid::nil()),
            working_directory: "/fixture/project".to_owned().try_into().unwrap(),
            requested_policy: ProviderRequestedPolicy {
                access: RouterAccess::WriteRestricted,
            },
            created_by: actor.clone(),
            approver: actor,
            updated_at_ms: 12,
            resume: Default::default(),
        };
        let attachment = ProviderRegistrationAttachment {
            machine_id: "019abcde-f001-7a23-8b45-6789abcdef23".parse().unwrap(),
            enrollment_id: "019abcde-f001-7a23-8b45-6789abcdef24"
                .to_owned()
                .try_into()
                .unwrap(),
            workspace_id: "019abcde-f001-7a23-8b45-6789abcdef25".parse().unwrap(),
            organization_id: "019abcde-f001-7a23-8b45-6789abcdef26"
                .to_owned()
                .try_into()
                .unwrap(),
        };
        let launch = ProviderRegistrationLaunch {
            central_grant_origin: false,
            agent_program: StoredHarness::Antigravity,
            session_kind: StoredSessionKind::Ordinary {},
            creator: ProviderRegistrationCreator::RouterOperator,
        };
        assert!(matches!(
            store
                .record_provider_launch(&record, &attachment, &launch)
                .await,
            Err(ProviderOperationStoreError::InvalidRecord)
        ));
        record.antigravity_account_id = Some(pin);
        store
            .record_provider_launch(&record, &attachment, &launch)
            .await
            .unwrap();
        let mut db = SqliteConnection::connect_with(
            &SqliteConnectOptions::new()
                .filename(rig.path().join("provider-operations.sqlite"))
                .read_only(true),
        )
        .await
        .unwrap();
        let observed:String=sqlx::query_scalar("SELECT antigravity_account_id FROM provider_session_records WHERE registration_phase='launched'").fetch_one(&mut db).await.unwrap();
        assert_eq!(observed, pin.to_string());
        if stage >= 4 {
            let central = ProviderSessionBinding::new(
                "019abcde-f001-7a23-8b45-6789abcdef27".parse().unwrap(),
            );
            store
                .save_provider_registration(&target, &attachment, &central, 13)
                .await
                .unwrap();
            if target_recorded || stage == 5 {
                store.record_target(&id, &target, 14).await.unwrap();
            }
        }
        if stage == 5 {
            store
                .record_terminal(
                    &id,
                    ProviderOperationEffect::Applied,
                    ProviderReconciliationState::Confirmed,
                    None,
                    15,
                )
                .await
                .unwrap();
        }
    }
    store.close().await.unwrap();
    let mut reopened = rig.store().await;
    let Some(ProviderOperationAdmissionResult::Existing(prior)) = reopened
        .admit_with_target(admission, None, None, Some(rig.accounts[1 - index]), || {
            true
        })
        .await
        .unwrap()
    else {
        panic!("same ID caused a second admission")
    };
    assert_eq!(prior.antigravity_account_id, Some(pin));
    let reconciled = reopened
        .reconcile_unowned_operation(prior, 20)
        .await
        .unwrap();
    let expected = match stage {
        1 => (
            ProviderOperationStage::Terminal,
            ProviderOperationEffect::None,
            ProviderReconciliationState::Confirmed,
        ),
        4 if target_recorded => (
            ProviderOperationStage::MayHaveDispatched,
            ProviderOperationEffect::Unknown,
            ProviderReconciliationState::Unresolved,
        ),
        5 => (
            ProviderOperationStage::Terminal,
            ProviderOperationEffect::Applied,
            ProviderReconciliationState::Confirmed,
        ),
        _ => (
            ProviderOperationStage::Terminal,
            ProviderOperationEffect::Unknown,
            ProviderReconciliationState::NotReconcilable,
        ),
    };
    assert_eq!(
        (
            reconciled.stage,
            reconciled.effect,
            reconciled.reconciliation_state
        ),
        expected
    );
    assert_eq!(
        reopened
            .session_record(&target)
            .await
            .unwrap()
            .map(|s| s.antigravity_account_id),
        (stage >= 4).then_some(Some(pin))
    );
    // The history is one create, whose end never holds other work back.
    assert_eq!(
        reopened
            .stored_uncertain_operations(&binding)
            .await
            .unwrap(),
        []
    );
}

#[test]
fn crash_history_preserves_launch_and_operation_facts() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut reach = ReachTracker::new(&[
        "admitted",
        "dispatched",
        "launched",
        "registered",
        "target",
        "settled",
    ]);
    eprintln!("crash storage seed=0xa675");
    hegel::Hegel::new(|case| {
        let stage = case.draw(gs::integers::<u8>().min_value(1).max_value(5));
        let account = usize::from(case.draw(gs::booleans()));
        let recorded = case.draw(gs::booleans());
        runtime.block_on(history(stage, account, recorded));
        reach.mark(match stage {
            1 => "admitted",
            2 => "dispatched",
            3 => "launched",
            4 if recorded => "target",
            4 => "registered",
            _ => "settled",
        });
    })
    .settings(hegel::Settings::new().seed(Some(0xa675)))
    .run();
    eprintln!("{reach:?}");
    reach.assert_all_reached();
}
