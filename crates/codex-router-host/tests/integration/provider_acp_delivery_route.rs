//! Provider route decisions before any client effect.

mod restored_mode_delivery;
mod restored_model_and_effort;

use crate::provider_fixture_launch;

use agent_automation::{
    ProviderAcpEffectEvidence, ProviderBindingReference, ProviderSettlementEffect,
    RouteEffectEvidence, SubmissionEffect,
};
use codex_router_host::{
    ExternalProviderRuntime, ExternalProviderSupervisor, ProviderAcpDeliveryRoute,
};
use collaboration_contracts::{
    AttemptReconciliation, AttemptReconciliationContext, DeliveryPrecondition, LoadPolicy,
    NOT_LOADED_REASON, ProviderConversationBackend, RoutePresence, SessionDeliveryRoute,
    SessionMessageDelivery,
    layer_zero::{DeliveryRequest as PreparedDeliveryRequest, PreparedPush},
};
use collaboration_protocol::{
    AttemptId, CodexGeneration, ConversationLoadRequest, ConversationOperationFailureKind,
    ConversationOperationWaitRequest, DeliveryClientReceipt, DeliveryCorrelationId,
    DeliveryOutcome, DeliveryRejectionReason, GenerationNumber, MessageDelivery, MessageText,
    OperationId, PositiveSeconds, ProviderOperationEffect, ProviderOperationKind,
    ProviderOperationStage, ProviderReconciliationState, ProviderRequestedPolicy,
    ProviderWorkingDirectory, PushId, RouterAccess,
};
use collaboration_runtime::{EndpointDirectory, SessionDeliveryRouter};
use serde_json::Value;
use std::{path::PathBuf, sync::Arc};
use switchboard_session_store::ProviderOperationStore;
use switchboard_session_store_contracts::{ProviderOperationAdmission, ProviderSessionRecord};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

#[path = "../support/provider_delivery_fixture.rs"]
mod provider_delivery_fixture;
use provider_delivery_fixture::{
    LivePeer, NoLivePeer, RecordedEvidence, StaleRunningClaimRoute,
    assert_uuid_v7_provider_reference, available_directory, cursor_prompt_fixture,
    exited_provider_fixture, no_load_fixture, provider_binding, refusing_load_fixture, request,
    target,
};

#[tokio::test]
async fn cursor_steer_rejects_before_evidence_or_client_io() {
    let fixture_clock = crate::provider_test_clock();
    let root = tempfile::Builder::new()
        .prefix("sock-")
        .tempdir_in("/tmp")
        .expect("provider root");
    let event_socket = root.path().join("busy-events.sock");
    let listener = tokio::net::UnixListener::bind(&event_socket).expect("fixture events");
    let captured = root.path().join("unexpected-send.json");
    let target = target();
    let binding = provider_binding(&target);
    let runtime = ExternalProviderRuntime::initialize(
        cursor_prompt_fixture(&event_socket, &captured),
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
            working_directory: ProviderWorkingDirectory::try_from("/tmp".to_owned()).expect("cwd"),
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
    let supervisor = Arc::new(
        ExternalProviderSupervisor::new(
            vec![runtime.into_binding(binding.clone())],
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
    let route = ProviderAcpDeliveryRoute::new(
        target.endpoint.service_id.clone(),
        std::iter::once(target.endpoint.clone()).collect(),
        available_directory(&target, &binding),
        Arc::clone(&supervisor),
        store,
        Arc::new(NoLivePeer),
        fixture_clock.clone(),
    );

    let first_evidence = RecordedEvidence(tokio::sync::Mutex::new(Vec::new()));
    let started = route
        .deliver(request(target.clone(), "first"), &first_evidence)
        .await
        .expect("first prompt")
        .into_receipt();
    assert!(matches!(started.outcome, DeliveryOutcome::Started));
    let (mut first_event, _) = listener.accept().await.expect("held prompt notice");
    let mut message = [0_u8; 5];
    first_event
        .read_exact(&mut message)
        .await
        .expect("fixture event");
    assert_eq!(&message, b"first");
    let evidence = RecordedEvidence(tokio::sync::Mutex::new(Vec::new()));

    let mut request = request(target, "hello");
    request.mode = MessageDelivery::Steer;
    let receipt = route
        .deliver(request, &evidence)
        .await
        .expect("delivery refusal")
        .into_receipt();

    assert!(
        matches!(receipt.outcome, DeliveryOutcome::Rejected(rejection)
        if rejection.reason == DeliveryRejectionReason::SteerUnsupported)
    );
    assert!(evidence.0.lock().await.is_empty());
    assert!(
        !captured.exists(),
        "the rejected steer never reached the agent"
    );
    first_event
        .write_all(b"x")
        .await
        .expect("release the held prompt");
    route.shutdown_queue().await;
    supervisor.shutdown().await.expect("supervisor shutdown");
}

include!("queued_cursor_delivery_cases.rs");

#[tokio::test]
async fn provider_load_auth_rejection_is_typed_without_session_new() {
    let fixture_clock = crate::provider_test_clock();
    let root = tempfile::Builder::new()
        .prefix("sock-")
        .tempdir_in("/tmp")
        .expect("provider root");
    let load_marker = root.path().join("load-method.txt");
    let target = target();
    let binding = provider_binding(&target);
    let runtime = ExternalProviderRuntime::initialize(
        refusing_load_fixture(&load_marker, -32000),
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
            working_directory: ProviderWorkingDirectory::try_from("/tmp".to_owned()).expect("cwd"),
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
    let supervisor = Arc::new(
        ExternalProviderSupervisor::new(
            vec![runtime.into_binding(binding.clone())],
            Arc::clone(&store),
            fixture_clock.clone(),
        )
        .expect("supervisor"),
    );
    let route = Arc::new(ProviderAcpDeliveryRoute::new(
        target.endpoint.service_id.clone(),
        std::iter::once(target.endpoint.clone()).collect(),
        available_directory(&target, &binding),
        Arc::clone(&supervisor),
        store,
        Arc::new(NoLivePeer),
        fixture_clock.clone(),
    ));
    assert_eq!(
        route.presence(&target).await.expect("provider presence"),
        RoutePresence::Wakeable
    );

    let stale_router =
        SessionDeliveryRouter::new(vec![Arc::new(StaleRunningClaimRoute(Arc::clone(&route)))]);
    let loaded_only_push_id = PushId::try_from("018f47d2-24d5-7a68-b9ec-6f759c394588".to_owned())
        .expect("UUIDv7 loaded-only push id");
    let loaded_only_line = MessageText::try_from(format!(
        "🧵 Main · \"held batch\" · router://00000000-0000-4000-8000-000000000001/push/{}",
        loaded_only_push_id.as_str()
    ))
    .expect("loaded-only push line");
    let loaded_only_correlation =
        DeliveryCorrelationId::try_from(loaded_only_push_id.as_str().to_owned())
            .expect("loaded-only push correlation");
    assert_eq!(
        loaded_only_correlation.as_str(),
        loaded_only_push_id.as_str()
    );
    let loaded_only_request = PreparedDeliveryRequest {
        payload: PreparedPush {
            push_id: loaded_only_push_id.clone(),
            line: loaded_only_line,
            load_policy: LoadPolicy::LoadedOnly,
        },
        target: target.clone(),
        mode: MessageDelivery::Auto,
        precondition: DeliveryPrecondition::Unpinned,
        correlation: loaded_only_correlation,
        attempt: AttemptId::generate(),
    };
    let loaded_only_evidence = RecordedEvidence(tokio::sync::Mutex::new(Vec::new()));
    let loaded_only_receipt = stale_router
        .deliver(loaded_only_request, &loaded_only_evidence)
        .await
        .expect("loaded-only stale-claim refusal")
        .into_receipt();
    assert!(matches!(
        loaded_only_receipt.outcome,
        DeliveryOutcome::NotSubmitted {
            retryable: true,
            ref reason,
        } if reason == NOT_LOADED_REASON
    ));
    assert!(!load_marker.exists());
    assert!(matches!(
        loaded_only_evidence.0.lock().await.as_slice(),
        [RouteEffectEvidence::ProviderAcp(after)]
            if after.submission == SubmissionEffect::NotDispatched
    ));

    let evidence = RecordedEvidence(tokio::sync::Mutex::new(Vec::new()));

    let receipt = route
        .deliver(request(target.clone(), "hello"), &evidence)
        .await
        .expect("load refusal")
        .into_receipt();

    let outcome = serde_json::to_value(&receipt.outcome).expect("receipt encoding");
    assert_eq!(outcome["kind"], "rejected");
    assert_eq!(outcome["reason"], "providerRejected");
    assert_eq!(outcome["clientCode"], -32000);
    assert!(!outcome.to_string().contains("must not escape"));
    assert_eq!(
        std::fs::read_to_string(load_marker).expect("method").trim(),
        "session/load"
    );
    assert!(matches!(evidence.0.lock().await.as_slice(),
        [RouteEffectEvidence::ProviderAcp(after)]
        if after.submission == SubmissionEffect::NotDispatched));
    route.shutdown_queue().await;
    supervisor.shutdown().await.expect("shutdown");
}

#[tokio::test]
async fn unadvertised_load_settles_not_submitted_without_sending_load() {
    let fixture_clock = crate::provider_test_clock();
    // ACP v1 initialization.mdx:245 requires an advertisement for session/load.
    // R9 settles a cold delivery as unsupported: load without sending it.
    let root = tempfile::Builder::new()
        .prefix("sock-")
        .tempdir_in("/tmp")
        .expect("provider root");
    let target = target();
    let binding = provider_binding(&target);
    let runtime = ExternalProviderRuntime::initialize(
        no_load_fixture(),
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
            working_directory: ProviderWorkingDirectory::try_from("/tmp".to_owned()).expect("cwd"),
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
    let supervisor = Arc::new(
        ExternalProviderSupervisor::new(
            vec![runtime.into_binding(binding.clone())],
            Arc::clone(&store),
            fixture_clock.clone(),
        )
        .expect("supervisor"),
    );
    let route = ProviderAcpDeliveryRoute::new(
        target.endpoint.service_id.clone(),
        std::iter::once(target.endpoint.clone()).collect(),
        available_directory(&target, &binding),
        Arc::clone(&supervisor),
        store,
        Arc::new(NoLivePeer),
        fixture_clock.clone(),
    );
    assert!(matches!(
        route.presence(&target).await.expect("provider presence"),
        RoutePresence::Unreachable { .. }
    ));
    let evidence = RecordedEvidence(tokio::sync::Mutex::new(Vec::new()));
    let receipt = route
        .deliver(request(target, "hello"), &evidence)
        .await
        .expect("delivery receipt");
    assert_eq!(
        receipt.unsent_cause(),
        Some(collaboration_contracts::UnsentCause::Refused(
            collaboration_contracts::NativeRefusalCode::Rejection(
                DeliveryRejectionReason::UnsupportedCapability
            )
        ))
    );
    let receipt = receipt.into_receipt();
    assert!(
        matches!(
            receipt.outcome,
            DeliveryOutcome::NotSubmitted { retryable: false, ref reason }
                if reason == "unsupported: load"
        ),
        "{receipt:?}"
    );
    route.shutdown_queue().await;
    supervisor.shutdown().await.expect("supervisor shutdown");
}

#[tokio::test]
async fn coded_provider_load_errors_keep_correlations_and_do_not_expose_acp_text() {
    let fixture_clock = crate::provider_test_clock();
    for (error_code, expected_kind, expected_reason, expected_explanation, code_label) in [
        (
            -32002,
            "rejected",
            Some("providerSessionNotFound"),
            "the provider no longer knows this session, so start a new session with the same setup",
            "provider code",
        ),
        (
            -32600,
            "rejected",
            Some("providerRejected"),
            "the provider refused to restore this session, so check the provider before retrying",
            "provider code",
        ),
        (
            -32000,
            "rejected",
            Some("providerRejected"),
            "the provider refused to restore this session, so check the provider before retrying",
            "provider code",
        ),
        (
            -32601,
            "notSubmitted",
            None,
            "provider ACP method is unsupported",
            "ACP code",
        ),
        (
            -32602,
            "notSubmitted",
            None,
            "provider ACP parameters are invalid",
            "ACP code",
        ),
        (
            -32800,
            "notSubmitted",
            None,
            "provider ACP request was cancelled",
            "ACP code",
        ),
    ] {
        let root = tempfile::Builder::new()
            .prefix("sock-")
            .tempdir_in("/tmp")
            .expect("provider root");
        let load_marker = root.path().join("load-method.txt");
        let target = target();
        let binding = provider_binding(&target);
        let runtime = ExternalProviderRuntime::initialize(
            refusing_load_fixture(&load_marker, error_code),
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
        let supervisor = Arc::new(
            ExternalProviderSupervisor::new(
                vec![runtime.into_binding(binding.clone())],
                Arc::clone(&store),
                fixture_clock.clone(),
            )
            .expect("supervisor"),
        );
        let route = ProviderAcpDeliveryRoute::new(
            target.endpoint.service_id.clone(),
            std::iter::once(target.endpoint.clone()).collect(),
            available_directory(&target, &binding),
            Arc::clone(&supervisor),
            Arc::clone(&store),
            Arc::new(NoLivePeer),
            fixture_clock.clone(),
        );
        let evidence = RecordedEvidence(tokio::sync::Mutex::new(Vec::new()));

        let receipt = route
            .deliver(request(target.clone(), "empty restart session"), &evidence)
            .await
            .expect("load refusal")
            .into_receipt();
        let outcome = serde_json::to_value(&receipt.outcome).expect("receipt encoding");

        assert_eq!(outcome["kind"], expected_kind);
        if let Some(expected_reason) = expected_reason {
            assert_eq!(outcome["reason"], expected_reason);
            assert_eq!(outcome["clientCode"], error_code);
            let detail = outcome["detail"].as_str().expect("rejection detail");
            assert!(detail.starts_with(expected_explanation), "{detail}");
            assert!(
                !detail.contains("provider fixture refusal") && !detail.contains("must not escape"),
                "ACP error data escaped: {outcome}"
            );
            assert_uuid_v7_provider_reference(detail, code_label, error_code);
        } else {
            assert_eq!(outcome["retryable"], false);
            let reason = outcome["reason"].as_str().expect("not-submitted reason");
            assert!(reason.starts_with(expected_explanation), "{reason}");
            assert!(
                !reason.contains("provider fixture refusal") && !reason.contains("must not escape"),
                "ACP error data escaped: {outcome}"
            );
            assert_uuid_v7_provider_reference(reason, code_label, error_code);
        }
        assert_eq!(
            std::fs::read_to_string(&load_marker)
                .expect("load marker")
                .trim(),
            "session/load"
        );
        assert!(matches!(evidence.0.lock().await.as_slice(),
            [RouteEffectEvidence::ProviderAcp(after)]
            if after.submission == SubmissionEffect::NotDispatched));

        let expected_explicit_failure = match error_code {
            -32601 => Some((
                ConversationOperationFailureKind::UnsupportedCapability,
                ProviderOperationEffect::None,
                "check the provider's restore support before retrying",
            )),
            -32602 => Some((
                ConversationOperationFailureKind::InvalidRequest,
                ProviderOperationEffect::None,
                "check the session setup before retrying",
            )),
            -32800 => Some((
                ConversationOperationFailureKind::ProviderRejected,
                ProviderOperationEffect::Unknown,
                "retry the restore when ready",
            )),
            _ => None,
        };
        if let Some((kind, effect, next_step)) = expected_explicit_failure {
            let id = OperationId::generate();
            supervisor
                .load(ConversationLoadRequest {
                    operation_id: id.clone(),
                    target: target.clone(),
                    generation: None,
                    working_directory: ProviderWorkingDirectory::try_from("/tmp".to_owned())
                        .expect("cwd"),
                    requested_by: target.clone().into(),
                    approver: target.into(),
                    requested_policy: ProviderRequestedPolicy {
                        access: RouterAccess::WriteRestricted,
                    },
                })
                .await
                .expect("explicit load admitted");
            let failure = supervisor
                .wait(ConversationOperationWaitRequest {
                    operation_id: id.clone(),
                    timeout_seconds: PositiveSeconds::try_from(5).expect("wait budget"),
                })
                .await
                .expect_err("explicit load refused");
            assert_eq!(failure.kind, kind);
            assert_eq!(failure.effect, effect);
            let message = String::from(failure.message);
            assert!(message.contains(next_step), "{message}");
            assert_uuid_v7_provider_reference(&message, "ACP code", error_code);
            let stored = store
                .lock()
                .await
                .inspect(&id)
                .await
                .expect("read explicit load")
                .expect("stored explicit load");
            assert_eq!(stored.stage, ProviderOperationStage::Terminal);
            assert_eq!(stored.effect, effect);
        }
        route.shutdown_queue().await;
        supervisor.shutdown().await.expect("shutdown");
    }
}

#[path = "../provider_acp_delivery_route/provider_failure_tests.rs"]
mod provider_failure_tests;
