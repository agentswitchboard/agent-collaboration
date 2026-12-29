use std::{os::unix::fs::PermissionsExt as _, path::Path, sync::Arc};

use central_tool_port::MessageFrontRefusal;
use router_clock::ManualClock;
use serde_json::{Value, json};
use switchboard_coordination_ports::message_tools::{
    MessageSendOutcome, MessageToolRefusal, MessageToolResult,
};
use switchboard_coordination_ports::wake_tools::{
    WakeSendArguments, WakeToolRefusal, WakeToolResult,
};
use switchboard_credentials_store::CREDENTIALS_DATABASE;
use switchboard_message_system::{FrontRefusal, MessageSystemStatus};

use super::message_startup::HostMessageStartup;
use super::{
    CollaborationRuntime, CollaborationRuntimeInputs, HostCollaborationInputs,
    RouterExecutableRelation, SocketAddr,
};

#[cfg(all(debug_assertions, feature = "runtime-test-support"))]
#[path = "persisted_wake_startup_test.rs"]
mod persisted_wake_startup;

#[cfg(all(debug_assertions, feature = "runtime-test-support"))]
#[path = "shipping_keep_warm_startup_test.rs"]
mod shipping_keep_warm_startup;

#[cfg(all(debug_assertions, feature = "runtime-test-support"))]
#[path = "wake_caller_refusal_test.rs"]
mod wake_caller_refusal;

#[cfg(all(debug_assertions, feature = "runtime-test-support"))]
#[path = "interactive_admission_startup_test.rs"]
mod interactive_admission_startup;

#[cfg(all(debug_assertions, feature = "runtime-test-support"))]
#[path = "admitted_chat_mcp_startup_test.rs"]
mod admitted_chat_mcp_startup;

#[cfg(all(debug_assertions, feature = "runtime-test-support"))]
#[path = "interactive_admission_cli_startup_test.rs"]
mod interactive_admission_cli_startup;

#[cfg(all(debug_assertions, feature = "runtime-test-support"))]
#[path = "rex_pane_journey_test.rs"]
mod rex_pane_journey;

fn private_root() -> tempfile::TempDir {
    let root = tempfile::tempdir().expect("isolated Host root");
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700))
        .expect("private Host root");
    root
}

fn clock() -> Arc<ManualClock> {
    Arc::new(ManualClock::new(
        "2030-03-17T17:46:40Z".parse().expect("fixed Host time"),
    ))
}

async fn start_host(
    root: &Path,
    startup: Option<HostMessageStartup>,
    clock: Arc<ManualClock>,
) -> CollaborationRuntime {
    start_host_with_providers(root, startup, clock, Vec::new()).await
}

async fn start_host_with_providers(
    root: &Path,
    startup: Option<HostMessageStartup>,
    clock: Arc<ManualClock>,
    providers: Vec<crate::ExternalProviderStartup>,
) -> CollaborationRuntime {
    CollaborationRuntime::start_for_host_with_router_proxy_endpoint(
        HostCollaborationInputs {
            collaboration_runtime: CollaborationRuntimeInputs {
                mcp_stdio_bridge: None,
                directory: root.to_owned(),
                codex_home: root.join("codex-fixture"),
                backend_socket: root.join("backend.sock"),
                mcp_bind: SocketAddr::from(([127, 0, 0, 1], 0)),
                native_schema: None,
                peer_registry_directory: Some(root.join("peers")),
                remote_control_server_name: None,
                owner_human_id: None,
            },
            message_roots: startup,
            antigravity_conversations_directory: Some(root.join("antigravity-conversations")),
            router_proxy_endpoint: SocketAddr::from(([127, 0, 0, 1], 1)),
            remote_access: None,
            harness_accounts_v2: false,
            provider_operation_retention_days: None,
            own_program_policy:
                super::startup_composition::runtime_start_entrypoints::runtime_test_own_program_policy(),
        },
        providers,
        Arc::new(collaboration_mcp::FixedRouterExecutableRelation(
            RouterExecutableRelation::Match,
        )),
        clock,
        &tokio_util::sync::CancellationToken::new(),
        None,
    )
    .await
    .expect("shipping Host composition")
}

#[tokio::test]
async fn unenrolled_host_refuses_message_custody_and_serves_collaboration() {
    let root = private_root();
    let startup = HostMessageStartup::new(root.path().to_owned(), root.path().join("secrets"));
    let runtime = start_host(root.path(), Some(startup), clock()).await;
    let mut status = runtime
        .message_system
        .as_ref()
        .expect("Router roots configured")
        .status();
    status
        .wait_for(|status| status.status == MessageSystemStatus::NotEnrolled)
        .await
        .expect("initial metadata observed");
    assert!(
        root.path().join(CREDENTIALS_DATABASE).is_file(),
        "Host read the credentials store"
    );
    assert_eq!(
        runtime
            .message_status()
            .map(|observation| observation.status),
        Some(MessageSystemStatus::NotEnrolled)
    );
    let front = runtime.message_front().expect("Router roots configured");
    assert!(matches!(front.custody(), Err(FrontRefusal::NotEnrolled)));

    let client = collaboration_client::CollaborationClient::connect(
        root.path(),
        "message-startup-proof",
        "1",
    )
    .await
    .expect("collaboration control surface still serves");
    assert_eq!(
        &client
            .installation_show()
            .await
            .expect("installation identity")
            .service_id,
        runtime.service_id()
    );
    drop(client);
    runtime.shutdown().await.expect("shut down unenrolled Host");
    assert!(matches!(front.custody(), Err(FrontRefusal::ShuttingDown)));
}

#[tokio::test]
async fn served_message_send_distinguishes_unenrolled_front_from_missing_link() {
    // The MCP client needs the TLS provider every process entry installs first.
    switchboard_outbound_tls::install_post_quantum_tls_provider().expect("TLS provider");
    let client = reqwest::Client::builder()
        .no_proxy()
        .build()
        .expect("MCP client");
    for (configured, expected, words) in [
        (
            true,
            MessageToolRefusal::Front(MessageFrontRefusal::NotEnrolled),
            "This Mac is not enrolled.",
        ),
        (
            false,
            MessageToolRefusal::NoMessageLink,
            "This Router has no message link.",
        ),
    ] {
        let root = private_root();
        let startup = configured
            .then(|| HostMessageStartup::new(root.path().to_owned(), root.path().join("secrets")));
        let runtime = start_host(root.path(), startup, clock()).await;
        if let Some(system) = &runtime.message_system {
            drop(
                system
                    .status()
                    .wait_for(|status| status.status == MessageSystemStatus::NotEnrolled)
                    .await
                    .expect("observe initial enrollment metadata"),
            );
        }
        let request = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": "message_send",
                "arguments": {
                    "callerSessionId": "message-startup-proof",
                    "to": {
                        "machineId": "019f0000-0000-7000-8000-00000000cd11",
                        "sessionId": "recipient"
                    },
                    "body": "the front must refuse this message"
                }
            }
        });
        let response = client
            .post(format!(
                "http://{}{}",
                runtime.mcp_listen_address(),
                collaboration_protocol::COORDINATION_MCP_PATH
            ))
            .header("Content-Type", "application/json")
            .header("Accept", "application/json, text/event-stream")
            .header("MCP-Protocol-Version", "2025-11-25")
            .body(request.to_string())
            .send()
            .await
            .expect("served MCP response")
            .error_for_status()
            .expect("MCP HTTP success")
            .bytes()
            .await
            .expect("MCP response body");
        let answer: Value = serde_json::from_slice(&response).expect("MCP JSON-RPC result");
        let result = &answer["result"];
        assert_eq!(result["isError"], true, "{answer}");
        assert_eq!(result["content"], json!([{"type": "text", "text": words}]));
        let structured: MessageToolResult<MessageSendOutcome> =
            serde_json::from_value(result["structuredContent"].clone())
                .expect("typed message refusal");
        assert_eq!(structured, MessageToolResult::Refused(expected));
        runtime.shutdown().await.expect("shut down Host fixture");
    }
}

#[cfg(all(debug_assertions, feature = "runtime-test-support"))]
#[tokio::test]
async fn shipping_host_refuses_wake_for_unknown_legacy_provisional_and_ended_callers() {
    use super::message_startup::HostMessageSystemFixture;
    use collaboration_central_tokio::test_support::start_production_link_fixture;
    use collaboration_protocol::{
        EndpointRef, ProviderIdentity, ProviderRequestedPolicy, RouterAccess, SessionRef,
    };
    use router_clock::RuntimeClock;
    use switchboard_central_link::DialAddress;
    use switchboard_message_system::test_support::EnrolledFixtureMac;
    use switchboard_session_store_contracts::ProviderSessionRecord;

    let root = private_root();
    let clock = clock();
    let central = start_production_link_fixture(clock.clone())
        .await
        .expect("local Central");
    let enrolled = Arc::new(
        EnrolledFixtureMac::enroll(
            central.root_path(),
            "shipping-wake-mac",
            clock.clone(),
            central
                .organization_id
                .as_str()
                .parse()
                .expect("fixture organization"),
            |machine| {
                let central = &central;
                async move {
                    let (enrollment, bearer) = central
                        .grant_machine(machine.as_str(), "019f0000-0000-7000-8000-00000000cd12")
                        .await
                        .expect("real machine enrollment");
                    (
                        enrollment.parse().expect("fixture enrollment"),
                        switchboard_machine_enrollment::SecretValue::new(bearer)
                            .expect("fixture bearer"),
                    )
                }
            },
        )
        .await,
    );
    let url = central
        .url(central.organization_id.as_str())
        .replacen("http://", "ws://", 1);
    let link = DialAddress::test_loopback(&url).expect("fixture link");
    let link_fixture = HostMessageSystemFixture::new(move |_, clock, recipients, events| {
        let enrolled = enrolled.clone();
        let link = link.clone();
        Box::pin(async move {
            enrolled
                .start_with_events(link, clock, recipients, |_| events)
                .await
                .system
        })
    });
    let startup = HostMessageStartup::new(root.path().to_owned(), root.path().join("secrets"))
        .with_fixture(Some(link_fixture));
    let configured = crate::ExternalProviderStartup::unavailable(
        collaboration_protocol::ProviderKind::Cursor,
        "fixture provides saved session rows".to_owned(),
        "fixture needs no provider process".to_owned(),
    )
    .expect("configured unavailable provider");
    let runtime =
        start_host_with_providers(root.path(), Some(startup), clock.clone(), vec![configured])
            .await;
    assert_eq!(
        runtime.message_status().map(|state| state.status),
        Some(MessageSystemStatus::Connected)
    );
    let client = collaboration_client::CollaborationClient::connect_fixture(
        root.path(),
        "wake-startup-proof",
        clock.clone(),
    )
    .await
    .expect("shipping coordination endpoint");
    let input: WakeSendArguments = serde_json::from_value(json!({
        "callerSessionId": "wake-startup-proof",
        "target": {"machineId":"019f0000-0000-7000-8000-00000000cd11","sessionId":"recipient"},
        "timing": {"kind":"at","at":"2030-03-17T17:50:00Z"},
        "expiry": {"kind":"none"}, "text": "check the job",
        "deliveryMode":"auto", "onExisting":"refuse",
    }))
    .expect("typed wake request");
    assert_eq!(
        client
            .wake_send(input.clone())
            .await
            .expect("served caller admission"),
        WakeToolResult::Refused(WakeToolRefusal::Caller(
            central_tool_port::MessageCallerRefusal::UnknownSession
        )),
    );
    let session = SessionRef {
        endpoint: EndpointRef {
            service_id: runtime.service_id().clone(),
            endpoint_id: "cursor-local"
                .to_owned()
                .try_into()
                .expect("fixture provider"),
        },
        session_id: "wake-startup-proof"
            .to_owned()
            .try_into()
            .expect("fixture session"),
    };
    let actor = ProviderIdentity::Session(session.clone());
    runtime
        .provider_store
        .as_ref()
        .expect("provider session catalogue")
        .lock()
        .await
        .record_session(&ProviderSessionRecord {
            account_profile_id: None,
            desired_state: Default::default(),
            antigravity_account_id: None,
            target: session.clone(),
            working_directory: root
                .path()
                .display()
                .to_string()
                .try_into()
                .expect("fixture directory"),
            requested_policy: ProviderRequestedPolicy {
                access: RouterAccess::WriteRestricted,
            },
            created_by: actor.clone(),
            approver: actor,
            updated_at_ms: clock.utc_now().timestamp_millis(),
            resume: Default::default(),
        })
        .await
        .expect("record a locally known session");
    assert_eq!(
        client
            .wake_send(input.clone())
            .await
            .expect("served wake_send result on coordination"),
        WakeToolResult::Refused(WakeToolRefusal::SessionNotAdmitted),
    );
    {
        use switchboard_coordination_ports::schedule_tools::{
            ScheduleListArguments, ScheduleToolRefusal, ScheduleToolResult,
        };
        let schedule: ScheduleListArguments =
            serde_json::from_value(json!({"callerSessionId":"wake-startup-proof"}))
                .expect("typed schedule request");
        assert_eq!(
            client
                .schedule_list(schedule)
                .await
                .expect("served schedule result on coordination"),
            ScheduleToolResult::Refused(ScheduleToolRefusal::SessionNotAdmitted),
        );
    }
    wake_caller_refusal::assert_no_wake_proof_or_command(
        &runtime, &central, &session, input, clock,
    )
    .await;
    drop(client);
    runtime.shutdown().await.expect("shut down the Host");
    central.close().await.expect("shut down Central");
}
