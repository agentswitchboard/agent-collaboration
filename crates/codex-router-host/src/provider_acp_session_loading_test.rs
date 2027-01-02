use super::*;
use crate::{ExternalProviderLaunch, ExternalProviderRuntime};
use collaboration_protocol::{
    CodexGeneration, EndpointId, EndpointRef, GenerationNumber, ProviderBindingId,
    ProviderBindingIdentity, ProviderCapabilities, ProviderCapability, ProviderCapabilityEvidence,
    ProviderCapabilityName, ProviderCapabilityStatus, ProviderKind, ProviderRequestedPolicy,
    ProviderRuntimeIdentity, ProviderTransport, ProviderWorkingDirectory, RouterAccess, SessionId,
    UuidIdentity,
};
use std::sync::Arc;
use switchboard_session_store::ProviderOperationStore;
use switchboard_session_store_contracts::ProviderSessionRecord;

struct FixtureOwnership(LiveSessionOwnership);

impl LiveSessionOwnershipCheck for FixtureOwnership {
    fn check<'a>(
        &'a self,
        _target: &'a SessionRef,
    ) -> collaboration_contracts::DeliveryFuture<'a, LiveSessionOwnership> {
        let result = self.0;
        Box::pin(async move { Ok(result) })
    }
}

fn fixture_launch(event_path: &std::path::Path, fail_load: bool) -> ExternalProviderLaunch {
    crate::external_provider_runtime::acp_scripted_fixture::launch_fixture_agent(
        "host-fifo-load-agent.ts",
        vec![
            "load".to_owned(),
            event_path.to_string_lossy().into_owned(),
            fail_load.to_string(),
        ],
    )
}

fn target() -> SessionRef {
    SessionRef {
        endpoint: EndpointRef {
            service_id: UuidIdentity::try_from("0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89".to_owned())
                .expect("service"),
            endpoint_id: EndpointId::try_from("claude-local".to_owned()).expect("endpoint"),
        },
        session_id: SessionId::try_from("fixture-session".to_owned()).expect("session"),
    }
}

fn binding(target: &SessionRef) -> ProviderBindingIdentity {
    ProviderBindingIdentity {
        endpoint: target.endpoint.clone(),
        binding_id: ProviderBindingId::try_from("fixture-binding".to_owned()).expect("binding"),
        runtime: ProviderRuntimeIdentity {
            provider: ProviderKind::ClaudeCode,
            runtime_name: "fixture-agent".to_owned().try_into().expect("runtime name"),
            runtime_version: None,
        },
        transport: ProviderTransport::StdioAcp,
        generation: CodexGeneration {
            service_epoch: UuidIdentity::try_from(
                "1ff962c5-7fa3-4c18-a5ca-1bbe8db09e80".to_owned(),
            )
            .expect("epoch"),
            generation: GenerationNumber::try_from(1).expect("generation"),
        },
        capabilities: ProviderCapabilities::try_from(vec![ProviderCapability {
            name: ProviderCapabilityName::Load,
            status: ProviderCapabilityStatus::Supported,
            evidence: ProviderCapabilityEvidence::Advertised,
        }])
        .expect("capabilities"),
    }
}

async fn recorded_session(
    root: &tempfile::TempDir,
) -> (
    ExternalProviderSupervisor,
    Arc<Mutex<ProviderOperationStore>>,
) {
    let event_path = root.path().join("provider-method.txt");
    let target = target();
    let store = Arc::new(tokio::sync::Mutex::new(
        ProviderOperationStore::open(&root.path().join("operations.sqlite"))
            .await
            .expect("store"),
    ));
    store
        .lock()
        .await
        .record_session(&ProviderSessionRecord {
            desired_state: Default::default(),
            antigravity_account_id: None,
            target: target.clone(),
            working_directory: ProviderWorkingDirectory::try_from(
                root.path().display().to_string(),
            )
            .expect("cwd"),
            requested_policy: ProviderRequestedPolicy {
                access: RouterAccess::WriteRestricted,
            },
            created_by: (target.clone()).into(),
            approver: (target.clone()).into(),
            updated_at_ms: 1,
            resume: Default::default(),
        })
        .await
        .expect("record");
    let runtime = ExternalProviderRuntime::initialize(
        fixture_launch(&event_path, false),
        std::sync::Arc::new(acp_provider_adapters::StandardAcpBehavior),
        crate::external_provider_runtime::acp_scripted_fixture::manual_clock(),
    )
    .await
    .expect("runtime");
    let supervisor = ExternalProviderSupervisor::new(
        vec![runtime.into_binding(binding(&target))],
        Arc::clone(&store),
        crate::external_provider_runtime::acp_scripted_fixture::manual_clock(),
    )
    .expect("supervisor");
    (supervisor, store)
}

#[tokio::test]
async fn recorded_session_loads_without_creating_a_replacement() {
    let root = tempfile::tempdir().expect("fixture root");
    let event_path = root.path().join("provider-method.txt");
    let target = target();
    let (supervisor, store) = recorded_session(&root).await;

    let result = ensure_provider_session_loaded(
        &supervisor,
        &store,
        &FixtureOwnership(LiveSessionOwnership::NotLive),
        &target,
        LoadPolicy::MayLoad,
    )
    .await;

    assert!(
        matches!(result, ProviderSessionLoadOutcome::Ready),
        "{result:?}"
    );
    assert_eq!(
        std::fs::read_to_string(event_path).expect("method"),
        "session/load"
    );
    supervisor.shutdown().await.expect("shutdown");
}

#[tokio::test]
async fn a_persisted_account_switch_blocks_the_load_until_its_receipt_commits() {
    use futures_util::FutureExt;
    use switchboard_session_payloads::session_account::{
        AccountSwitchTiming, SessionAccountSwitchOutcome,
    };
    use switchboard_session_store::account_switch::SwitchAddress;

    let root = tempfile::tempdir().unwrap();
    let event_path = root.path().join("provider-method.txt");
    let (supervisor, store) = recorded_session(&root).await;
    let target = target();
    let address = SwitchAddress {
        service: &String::from(target.endpoint.service_id.clone()),
        endpoint: &String::from(target.endpoint.endpoint_id.clone()),
        session: &String::from(target.session_id.clone()),
        session_key: "fixture",
    };
    let pending = serde_json::from_value(serde_json::json!({
        "phase": "RebindingAffinity",
        "operation": {
            "request_id": "01890f2e-7b4c-7cc0-98c4-000000000001",
            "switch_id": "01890f2e-7b4c-7cc0-98c4-000000000002",
            "route": {"Proxy": {"from": null}},
            "to": "b",
            "to_label": "B",
            "warnings": [],
            "timing": AccountSwitchTiming::AtTurnEnd
        }
    }))
    .unwrap();
    {
        let mut writer = store.lock().await;
        let idle = writer.account_switch_state(&address).await.unwrap();
        writer
            .persist_account_switch(&address, &idle, &pending, 2)
            .await
            .unwrap();
    }

    let mut load = std::pin::pin!(ensure_provider_session_loaded(
        &supervisor,
        &store,
        &FixtureOwnership(LiveSessionOwnership::NotLive),
        &target,
        LoadPolicy::MayLoad,
    ));
    // Poll the load first, then acquire the store after its switch query releases it.
    let mut writer = tokio::select! {
        biased;
        result = &mut load => panic!("load completed during the switch: {result:?}"),
        writer = store.lock() => writer,
    };
    assert!(
        supervisor
            .session_load_turn(&target)
            .now_or_never()
            .is_some()
    );
    assert!(!event_path.exists());

    let (request, _) = pending.active().unwrap();
    let outcome = SessionAccountSwitchOutcome::Switched {
        switch_id: request.switch_id.to_string(),
        from_profile_id: None,
        to_profile_id: request.to.clone(),
        to_label: request.to_label.clone(),
        warnings: vec![],
    };
    let receipt = "01890f2e-7b4c-7cc0-98c4-000000000003".parse().unwrap();
    writer
        .atomic_commit_receipt_and_clear_switch(&address, request, &receipt, &outcome, 3)
        .await
        .unwrap();
    drop(writer);
    assert_eq!(load.await, ProviderSessionLoadOutcome::Ready);
    assert_eq!(std::fs::read_to_string(event_path).unwrap(), "session/load");
    supervisor.shutdown().await.unwrap();
}

#[tokio::test]
async fn live_peer_prevents_provider_load() {
    let root = tempfile::tempdir().expect("fixture root");
    let event_path = root.path().join("provider-method.txt");
    let target = target();
    let store = Arc::new(tokio::sync::Mutex::new(
        ProviderOperationStore::open(&root.path().join("operations.sqlite"))
            .await
            .expect("store"),
    ));
    store
        .lock()
        .await
        .record_session(&ProviderSessionRecord {
            desired_state: Default::default(),
            antigravity_account_id: None,
            target: target.clone(),
            working_directory: ProviderWorkingDirectory::try_from(
                root.path().display().to_string(),
            )
            .expect("cwd"),
            requested_policy: ProviderRequestedPolicy {
                access: RouterAccess::WriteRestricted,
            },
            created_by: (target.clone()).into(),
            approver: (target.clone()).into(),
            updated_at_ms: 1,
            resume: Default::default(),
        })
        .await
        .expect("record");
    let runtime = ExternalProviderRuntime::initialize(
        fixture_launch(&event_path, false),
        std::sync::Arc::new(acp_provider_adapters::StandardAcpBehavior),
        crate::external_provider_runtime::acp_scripted_fixture::manual_clock(),
    )
    .await
    .expect("runtime");
    let supervisor = ExternalProviderSupervisor::new(
        vec![runtime.into_binding(binding(&target))],
        Arc::clone(&store),
        crate::external_provider_runtime::acp_scripted_fixture::manual_clock(),
    )
    .expect("supervisor");

    let result = ensure_provider_session_loaded(
        &supervisor,
        &store,
        &FixtureOwnership(LiveSessionOwnership::LiveWritable),
        &target,
        LoadPolicy::MayLoad,
    )
    .await;

    assert!(matches!(result, ProviderSessionLoadOutcome::LiveElsewhere));
    assert!(!event_path.exists());
    supervisor.shutdown().await.expect("shutdown");
}

#[tokio::test]
async fn rejected_load_preserves_provider_code_without_creating_replacement() {
    let root = tempfile::tempdir().expect("fixture root");
    let event_path = root.path().join("provider-method.txt");
    let target = target();
    let store = Arc::new(tokio::sync::Mutex::new(
        ProviderOperationStore::open(&root.path().join("operations.sqlite"))
            .await
            .expect("store"),
    ));
    store
        .lock()
        .await
        .record_session(&ProviderSessionRecord {
            desired_state: Default::default(),
            antigravity_account_id: None,
            target: target.clone(),
            working_directory: ProviderWorkingDirectory::try_from(
                root.path().display().to_string(),
            )
            .expect("cwd"),
            requested_policy: ProviderRequestedPolicy {
                access: RouterAccess::WriteRestricted,
            },
            created_by: (target.clone()).into(),
            approver: (target.clone()).into(),
            updated_at_ms: 1,
            resume: Default::default(),
        })
        .await
        .expect("record");
    let runtime = ExternalProviderRuntime::initialize(
        fixture_launch(&event_path, true),
        std::sync::Arc::new(acp_provider_adapters::StandardAcpBehavior),
        crate::external_provider_runtime::acp_scripted_fixture::manual_clock(),
    )
    .await
    .expect("runtime");
    let supervisor = ExternalProviderSupervisor::new(
        vec![runtime.into_binding(binding(&target))],
        Arc::clone(&store),
        crate::external_provider_runtime::acp_scripted_fixture::manual_clock(),
    )
    .expect("supervisor");

    let result = ensure_provider_session_loaded(
        &supervisor,
        &store,
        &FixtureOwnership(LiveSessionOwnership::NotLive),
        &target,
        LoadPolicy::MayLoad,
    )
    .await;

    assert!(
        matches!(&result, ProviderSessionLoadOutcome::Rejected { phase: provider_session_machines::session_owner::RestorePhase::Attempted, reason: ProviderSessionLoadRejection::ProviderRejected { code, .. } } if *code == -32001),
        "{result:?}"
    );
    assert_eq!(
        std::fs::read_to_string(event_path).expect("method"),
        "session/load"
    );
    supervisor.shutdown().await.expect("shutdown");
}

#[test]
fn coded_host_load_projection_preserves_the_attempted_result() {
    use crate::external_provider_supervisor::coded_restore_failure_cases::{
        CASES, CODE, REFERENCE,
    };
    use collaboration_protocol::DeliveryCorrelationId;
    use provider_session_machines::session_owner::{ProviderWireFailure, RestorePhase};

    for (wire, _, _, _, _, restore, rejected) in CASES {
        let failure = ProviderWireFailure {
            kind: wire,
            code: CODE,
            correlation_id: REFERENCE,
        };
        let outcome = coded_load_outcome(failure);
        if let Some(session_not_found) = rejected {
            let reference =
                DeliveryCorrelationId::try_from(REFERENCE.to_string()).expect("valid reference");
            let reason = if session_not_found {
                ProviderSessionLoadRejection::SessionNotFound {
                    code: CODE,
                    correlation_id: reference,
                }
            } else {
                ProviderSessionLoadRejection::ProviderRejected {
                    code: CODE,
                    correlation_id: reference,
                }
            };
            assert_eq!(
                outcome,
                ProviderSessionLoadOutcome::Rejected {
                    phase: RestorePhase::Attempted,
                    reason
                }
            );
        } else {
            let wording = format!(
                "{restore} (ACP code -32017; reference 01981f2b-d79c-7abc-8000-000000000001)"
            );
            assert_eq!(
                outcome,
                ProviderSessionLoadOutcome::Unavailable {
                    phase: RestorePhase::Attempted,
                    reason: wording
                }
            );
        }
    }
}
