//! Explicit queue mode is shared by both ACP providers.
use crate::provider_fixture_launch;

use agent_automation::{RouteEffectEvidence, SubmissionEffect};
use codex_router_host::{
    ExternalProviderLaunch, ExternalProviderRuntime, ExternalProviderSupervisor,
    LiveSessionOwnership, LiveSessionOwnershipCheck, ProviderAcpDeliveryRoute,
};
use collaboration_contracts::AttemptEvidenceSink;
use collaboration_contracts::DeliveryFuture;
use collaboration_contracts::DeliveryPrecondition;
use collaboration_contracts::SessionDeliveryRoute;
use collaboration_contracts::layer_zero::DeliveryRequest;
use collaboration_contracts::layer_zero::PreparedPush;
use collaboration_protocol::{
    AttemptId, ChannelDescription, CodexGeneration, DeliveryClientReceipt, DeliveryCorrelationId,
    DeliveryOutcome, EndpointAvailability, EndpointDescription, EndpointId, EndpointRef,
    GenerationNumber, MessageDelivery, MessageText, NonEmptyText, ObservationTimestamp,
    ProviderBindingId, ProviderBindingIdentity, ProviderCapabilities, ProviderCapability,
    ProviderCapabilityEvidence, ProviderCapabilityName, ProviderCapabilityStatus, ProviderKind,
    ProviderRequestedPolicy, ProviderRuntimeIdentity, ProviderTransport, ProviderWorkingDirectory,
    PushId, RouterAccess, SessionId, SessionRef, UuidIdentity,
};
use collaboration_runtime::EndpointDirectory;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
use switchboard_session_store::ProviderOperationStore;
use switchboard_session_store_contracts::ProviderSessionRecord;
use tokio::io::AsyncReadExt as _;

struct NoLivePeer;
impl LiveSessionOwnershipCheck for NoLivePeer {
    fn check<'a>(&'a self, _target: &'a SessionRef) -> DeliveryFuture<'a, LiveSessionOwnership> {
        Box::pin(async { Ok(LiveSessionOwnership::NotLive) })
    }
}

struct RecordedEvidence(
    tokio::sync::Mutex<Vec<RouteEffectEvidence<SessionRef, CodexGeneration>>>,
    Arc<RetainedDispatchEvidence>,
);

#[derive(Default)]
struct RetainedDispatchEvidence(
    tokio::sync::Mutex<Vec<RouteEffectEvidence<SessionRef, CodexGeneration>>>,
);

impl AttemptEvidenceSink for RetainedDispatchEvidence {
    fn record(
        &self,
        evidence: RouteEffectEvidence<SessionRef, CodexGeneration>,
    ) -> DeliveryFuture<'_, ()> {
        Box::pin(async move {
            self.0.lock().await.push(evidence);
            Ok(())
        })
    }
}

impl AttemptEvidenceSink for RecordedEvidence {
    fn retain_queued_dispatch(&self) -> Option<std::sync::Arc<dyn AttemptEvidenceSink>> {
        Some(self.1.clone())
    }

    fn record(
        &self,
        evidence: RouteEffectEvidence<SessionRef, CodexGeneration>,
    ) -> DeliveryFuture<'_, ()> {
        Box::pin(async move {
            self.0.lock().await.push(evidence);
            Ok(())
        })
    }
}

fn one_prompt_fixture(event_socket: &Path) -> ExternalProviderLaunch {
    provider_fixture_launch::launch(
        "provider-delivery-route-agent.ts",
        vec![
            "queue".to_owned(),
            event_socket.to_string_lossy().into_owned(),
        ],
    )
}

#[tokio::test]
async fn idle_explicit_queue_is_accepted_and_drains_for_both_providers() {
    let fixture_clock = crate::provider_test_clock();
    for (endpoint_id, provider) in [
        ("claude-local", ProviderKind::ClaudeCode),
        ("cursor-local", ProviderKind::Cursor),
    ] {
        let root = tempfile::Builder::new()
            .prefix("sock-")
            .tempdir_in("/tmp")
            .expect("fixture root");
        let event_socket = root.path().join("queue-event.sock");
        let listener = tokio::net::UnixListener::bind(&event_socket).expect("event listener");
        let service_id = UuidIdentity::try_from("0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89".to_owned())
            .expect("service");
        let target = SessionRef {
            endpoint: EndpointRef {
                service_id: service_id.clone(),
                endpoint_id: EndpointId::try_from(endpoint_id.to_owned()).expect("endpoint"),
            },
            session_id: SessionId::try_from("fixture-session".to_owned()).expect("session"),
        };
        let generation = CodexGeneration {
            service_epoch: UuidIdentity::try_from(
                "1ff962c5-7fa3-4c18-a5ca-1bbe8db09e80".to_owned(),
            )
            .expect("epoch"),
            generation: GenerationNumber::try_from(1).expect("generation"),
        };
        let runtime_identity = ProviderRuntimeIdentity {
            provider,
            runtime_name: NonEmptyText::try_from("queue-fixture".to_owned()).expect("runtime"),
            runtime_version: None,
        };
        let capabilities = ProviderCapabilities::try_from(vec![ProviderCapability {
            name: ProviderCapabilityName::Prompt,
            status: ProviderCapabilityStatus::Supported,
            evidence: ProviderCapabilityEvidence::Advertised,
        }])
        .expect("capabilities");
        let binding_id =
            ProviderBindingId::try_from("queue-fixture-binding".to_owned()).expect("binding");
        let binding = ProviderBindingIdentity {
            endpoint: target.endpoint.clone(),
            binding_id: binding_id.clone(),
            runtime: runtime_identity.clone(),
            transport: ProviderTransport::StdioAcp,
            generation: generation.clone(),
            capabilities: capabilities.clone(),
        };
        let runtime = ExternalProviderRuntime::initialize(
            one_prompt_fixture(&event_socket),
            std::sync::Arc::new(acp_provider_adapters::StandardAcpBehavior),
            fixture_clock.clone(),
        )
        .await
        .expect("fixture provider");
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
                working_directory: ProviderWorkingDirectory::try_from("/tmp".to_owned())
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
            .expect("session record");
        let fixture_retirement = runtime.retirement();
        let supervisor = Arc::new(
            ExternalProviderSupervisor::new(
                vec![runtime.into_binding(binding)],
                Arc::clone(&store),
                fixture_clock.clone(),
            )
            .expect("supervisor"),
        );
        let created = supervisor
            .open_provider_fixture(&target.endpoint, PathBuf::from("/tmp"))
            .await
            .expect("session/new");
        assert_eq!(created, String::from(target.session_id.clone()));
        let directory = EndpointDirectory::new(service_id.clone());
        directory
            .publish(EndpointDescription {
                endpoint: target.endpoint.clone(),
                label: NonEmptyText::try_from("Provider".to_owned()).expect("label"),
                availability: EndpointAvailability::Available {
                    observed_at: ObservationTimestamp::try_from("2026-09-24T12:00:00Z".to_owned())
                        .expect("time"),
                },
                channels: vec![ChannelDescription::ExternalProvider {
                    transport: ProviderTransport::StdioAcp,
                    binding_id,
                    binding_generation: generation.generation,
                    runtime: runtime_identity,
                    capabilities,
                    auto_realization: None,
                }],
            })
            .expect("endpoint");
        let route = ProviderAcpDeliveryRoute::new(
            service_id,
            std::iter::once(target.endpoint.clone()).collect(),
            directory,
            Arc::clone(&supervisor),
            store,
            Arc::new(NoLivePeer),
            fixture_clock.clone(),
        );
        let evidence = RecordedEvidence(tokio::sync::Mutex::new(Vec::new()), Arc::default());
        let attempt = AttemptId::generate();
        let push_id = PushId::try_from(attempt.as_str().to_owned()).expect("UUIDv7 push id");
        let correlation = DeliveryCorrelationId::try_from(push_id.as_str().to_owned())
            .expect("push id correlation");
        let line = MessageText::try_from(format!(
            "✉️ sender · \"queued work\" · router://{}/push/{}",
            String::from(target.endpoint.service_id.clone()),
            push_id.as_str()
        ))
        .expect("prepared push line");

        let receipt = route
            .deliver(
                DeliveryRequest {
                    payload: PreparedPush {
                        push_id,
                        line,
                        load_policy: collaboration_contracts::LoadPolicy::MayLoad,
                    },
                    target,
                    mode: MessageDelivery::Queue,
                    precondition: DeliveryPrecondition::Unpinned,
                    correlation,
                    attempt: attempt.clone(),
                },
                &evidence,
            )
            .await
            .expect("queue delivery");

        assert!(
            matches!(receipt.receipt().outcome.clone(), DeliveryOutcome::Queued),
            "{endpoint_id}"
        );
        assert!(
            matches!(receipt.receipt().client,
            Some(DeliveryClientReceipt::ProviderAcp { ref operation_id })
            if operation_id.as_str() == attempt.as_str()),
            "{endpoint_id}"
        );
        assert!(
            matches!(evidence.0.lock().await.as_slice(), [RouteEffectEvidence::ProviderAcp(effect)]
            if effect.submission == SubmissionEffect::RouterQueued),
            "{endpoint_id}"
        );
        let (mut stream, _) = crate::provider_socket_event(&listener, &fixture_retirement)
            .await
            .expect("queued prompt event");
        let mut marker = Vec::new();
        stream.read_to_end(&mut marker).await.expect("event bytes");
        assert_eq!(marker, b"queued-prompt", "{endpoint_id}");
        assert!(matches!(
            evidence.1.0.lock().await.as_slice(),
            [RouteEffectEvidence::ProviderAcp(effect)]
                if effect.submission == SubmissionEffect::Dispatching
        ));
        route.shutdown_queue().await;
        supervisor.shutdown().await.expect("shutdown");
    }
}
