//! Production `ExternalProviderSupervisor::close` proofs for REV-01:
//! - Refused close (`CloseOutcome::RefusedLive`) leaves live approvals Waiting on real Central
//!   and keeps the session bound.
//! - Authoritative close (`CloseOutcome::Confirmed`) emits `SessionClosed`, records owed `Stop`
//!   on real Central, and retires the session binding.

use std::sync::Arc;

use approval_request_protocol::{ApprovalListFilter, ApprovalListReply, ApprovalReadReply};
use central_person_link_client::test_support::{
    fixture_authority::FixturePerson, fixture_signin::ApprovalSignIn,
};
use collaboration_central_conformance::{
    session_link_scenarios::{SESSION_WORKSPACE, session_workspace_member_batch},
    signin_fixtures::{
        ORGANIZATION, OWNER, OWNER_SUBJECT, POLICY, Person, SESSION,
        person_link::{LinkRoute, client_link_bearer},
    },
};
use collaboration_central_tokio::test_support::start_session_link_fixture;
use collaboration_contracts::ProviderConversationBackend as _;
use collaboration_protocol::{
    ConversationCloseRequest, ConversationCreateRequest, ConversationOperationFailureKind,
    ConversationOperationSettlement, ConversationOperationWaitOutput,
    ConversationOperationWaitRequest, ConversationPromptRequest, EndpointId, MessageContent,
    MessageDelivery, MessageText, OperationId, PositiveSeconds, ProviderIdentity, ProviderKind,
    ProviderRequestedPolicy, ProviderRequestedSettings, RouterAccess, SessionRef,
};
use router_clock::ManualClock;
use serde_json::json;
use switchboard_central_link::DialAddress;
use switchboard_message_system::{
    CloseReport,
    test_support::{EPOCH, EnrolledFixtureMac, KnownRecipient},
};
use switchboard_session_registration::{OperatorWorkspaceSelection, ProviderStartAuthority};
use switchboard_session_store::ProviderOperationStore;
use tokio::sync::Mutex;

use super::super::binding as test_binding;
use crate::{
    ExternalProviderRuntime, ExternalProviderSupervisor, compose_approval_core,
    external_provider_runtime::acp_scripted_fixture::AcpFixtureScript,
};
use codex_router_secret_store::data_key_custody::{
    KeychainAccess, KeychainAccessError, KeychainDataKeyCustody,
};

struct CloseFixtureKeychain;
impl KeychainAccess for CloseFixtureKeychain {
    fn read_secret(&self, _: &str, _: &str) -> Result<Option<Vec<u8>>, KeychainAccessError> {
        Ok(Some(vec![0x71; 32]))
    }
    fn add_secret(&self, _: &str, _: &str, _: &[u8]) -> Result<(), KeychainAccessError> {
        Err(KeychainAccessError::Unavailable)
    }
}

fn close_approval_script(root: &std::path::Path) -> crate::ExternalProviderLaunch {
    let config = json!({"configOptions": [{
        "id": "mode", "name": "Mode", "category": "mode", "type": "select", "currentValue": "plan",
        "options": [{"value": "plan", "name": "Plan"}, {"value": "default", "name": "Default"}]
    }]});
    let mut created = config.clone();
    created["sessionId"] = json!("rev01-session-1");
    created["configOptions"][0]["currentValue"] = json!("default");
    AcpFixtureScript::new()
        .expect_request("init", "initialize", json!({"protocolVersion": 1}))
        .respond(
            "init",
            json!({
                "protocolVersion": 1,
                "agentCapabilities": {"sessionCapabilities": {"close": {}}},
                "agentInfo": {"name": "rev01-close-fixture", "version": "1"}
            }),
        )
        .expect_request("start", "session/new", json!({}))
        .respond("start", created)
        .expect_request(
            "mode",
            "session/set_config_option",
            json!({"sessionId": "rev01-session-1", "configId": "mode", "value": "plan"}),
        )
        .respond("mode", config)
        .expect_request(
            "prompt",
            "session/prompt",
            json!({"sessionId": "rev01-session-1"}),
        )
        // Admit a session-scoped form wait during the prompt, then finish the prompt so the
        // form wait remains LIVE while the session is idle.
        .send(json!({
            "jsonrpc": "2.0",
            "id": 801,
            "method": "elicitation/create",
            "params": {
                "mode": "form",
                "sessionId": "rev01-session-1",
                "message": "Approval surviving refused close",
                "requestedSchema": {
                    "type": "object",
                    "properties": {"note": {"type": "string"}}
                }
            }
        }))
        .respond("prompt", json!({"stopReason": "end_turn"}))
        // 1st session/close is REFUSED by the provider (CloseOutcome::RefusedLive).
        .expect_request(
            "close_refused",
            "session/close",
            json!({"sessionId": "rev01-session-1"}),
        )
        .respond_error("close_refused", -32000)
        // 2nd session/close is CONFIRMED by the provider (CloseOutcome::Confirmed), which triggers
        // authoritative SessionClosed -> local cancel reply for id 801 + owed Stop on Central!
        .expect_request(
            "close_confirmed",
            "session/close",
            json!({"sessionId": "rev01-session-1"}),
        )
        .respond("close_confirmed", json!({}))
        .expect_message(json!({"jsonrpc": "2.0", "id": 801, "result": {"action": "cancel"}}))
        .record_diagnostics(root.join("close-fixture-error"))
        .launch()
}

#[tokio::test]
async fn production_close_preserves_approval_on_refusal_and_stops_on_confirmed_close() {
    let clock = Arc::new(ManualClock::new(EPOCH.parse().expect("epoch")));
    let central = start_session_link_fixture(clock.clone())
        .await
        .expect("central");
    let runtime = central
        .host
        .central(&central.organization_id)
        .await
        .expect("central runtime");
    for floor in [
        json!({"kind":"organization","organizationId":ORGANIZATION,"revision":3,"state":"active","permissionPolicyDigest":POLICY}),
        json!({"kind":"person","organizationId":ORGANIZATION,"personId":OWNER,"subjectId":OWNER_SUBJECT,"revision":4,"state":"active"}),
    ] {
        runtime
            .deliver_authorization_revision(&serde_json::from_value(floor).expect("floor"))
            .await
            .expect("deliver revision");
    }
    // The Owner approves only in a workspace they joined (`initiative/D123`).
    runtime
        .runtime()
        .statement_host()
        .run_batch(session_workspace_member_batch(OWNER))
        .await
        .expect("owner membership");
    let signin = ApprovalSignIn::start(
        clock.clone(),
        central.origin(),
        FixturePerson {
            organization: ORGANIZATION,
            person: OWNER,
            subject: OWNER_SUBJECT,
            policy: POLICY,
            session: SESSION,
        },
        |now, _| {
            let mut person = Person::owner(ORGANIZATION, now).expect("person");
            person.second_factor_at = Some(now - 30);
            client_link_bearer(&person, LinkRoute::Cli, now, 300, 600).expect("bearer")
        },
    )
    .await;

    let central_ref = &central;
    let enrolled = EnrolledFixtureMac::enroll(
        central.root_path(),
        "rev01-close-mac",
        clock.clone(),
        central.organization_id.as_str().parse().expect("org"),
        |machine| async move {
            let (enrollment, token) = central_ref
                .grant_machine(machine.as_str(), "019f0000-0000-7000-8000-00000000ef01")
                .await
                .expect("grant");
            (
                enrollment.parse().expect("enrollment"),
                switchboard_machine_enrollment::SecretValue::new(token).expect("secret"),
            )
        },
    )
    .await;
    central
        .allow_session_workspace(enrolled.address.machine_id.as_str())
        .await
        .expect("allow workspace");

    let host_root = tempfile::tempdir().expect("host root");
    let provider = ExternalProviderRuntime::initialize(
        close_approval_script(host_root.path()),
        Arc::new(acp_provider_adapters::ClaudeAcpBehavior::new(
            acp_provider_adapters::ClaudeSkillSource::Annotated,
        )),
        clock.clone(),
    )
    .await
    .expect("provider");
    let mut binding = test_binding();
    binding.endpoint.endpoint_id = EndpointId::try_from("claude-local".to_owned()).expect("ep");
    binding.runtime.provider = ProviderKind::ClaudeCode;
    let store = Arc::new(Mutex::new(
        ProviderOperationStore::open(&host_root.path().join("provider.sqlite"))
            .await
            .expect("store"),
    ));
    let supervisor = Arc::new(
        ExternalProviderSupervisor::new(
            vec![provider.into_binding(binding.clone())],
            store.clone(),
            clock.clone(),
        )
        .expect("supervisor"),
    );

    // Exact shipped Host composition order: compose_approval_core -> attach_approval_custody -> start link.
    let session_log = switchboard_session_events::SessionLogWriter::open_running_for_test(
        &host_root
            .path()
            .join(switchboard_session_events::SESSION_LOG_FILE_NAME),
        clock.clone(),
    )
    .await
    .expect("session log");
    let core = compose_approval_core(
        clock.clone(),
        supervisor.approval_session_record(),
        session_log,
        crate::ApprovalLogEffects::default(),
    );
    supervisor.attach_approval_custody(
        core.acp_attachment.clone(),
        core.session_binding_port.clone(),
        core.owner_values.clone(),
    );
    let bridge = core.link_bridge.clone();
    let dial = DialAddress::test_loopback(
        &central
            .url(central.organization_id.as_str())
            .replacen("http://", "ws://", 1),
    )
    .expect("dial");
    let mac = enrolled
        .start_with_events(
            dial,
            clock.clone(),
            Arc::new(KnownRecipient(enrolled.address.session_id.clone())),
            move |events| events.with_approval_link(bridge),
        )
        .await;
    for _ in 0..256 {
        if core.link_bridge.current_router_run().is_some() {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert!(core.link_bridge.current_router_run().is_some());

    let credentials = Arc::new(tokio::sync::Mutex::new(
        switchboard_credentials_store::CredentialsStore::open_in_directory(host_root.path())
            .await
            .expect("credentials store"),
    ));
    supervisor.require_central_start_authority(
        store.clone(),
        mac.system.central_calls(),
        KeychainDataKeyCustody::with_keychain(
            enrolled.root().join("secrets"),
            Arc::new(CloseFixtureKeychain),
        ),
        credentials,
        host_root.path(),
    );

    let caller: ProviderIdentity =
        serde_json::from_value(json!({"humanId": "rev01-operator"})).expect("caller");
    let create_op = OperationId::try_from("019f0000-0000-7000-8000-00000000ef10".to_owned())
        .expect("create op");
    let create_req = ConversationCreateRequest {
        session_kind: None,
        operation_id: create_op.clone(),
        endpoint: binding.endpoint.clone(),
        generation: None,
        working_directory: host_root
            .path()
            .display()
            .to_string()
            .try_into()
            .expect("cwd"),
        created_by: caller.clone(),
        approver: caller.clone(),
        requested_policy: ProviderRequestedPolicy {
            access: RouterAccess::WriteRestricted,
        },
        settings: Some(ProviderRequestedSettings {
            mode: Some("plan".to_owned()),
            ..Default::default()
        }),
        work_roots: Vec::new(),

        target_machine_id: None,
        full_access_approval_id: None,
    };
    let admitted = supervisor
        .services
        .central_start_admission
        .get()
        .expect("registrar")
        .admit_fixture_start(
            create_req,
            ProviderStartAuthority::Operator {
                workspace: OperatorWorkspaceSelection::Named(
                    SESSION_WORKSPACE.parse().expect("ws"),
                ),
            },
        )
        .unwrap_or_else(|error| panic!("admit failed: {}", error.message()));
    supervisor.create_admitted(admitted).await.expect("create");
    let wait_req = |operation_id| ConversationOperationWaitRequest {
        operation_id,
        timeout_seconds: PositiveSeconds::try_from(10).expect("secs"),
    };
    let created = supervisor.wait(wait_req(create_op)).await.expect("created");
    let target = match created.output {
        ConversationOperationWaitOutput::Available {
            settlement: ConversationOperationSettlement::Created { target, .. },
        } => target,
        other => panic!("expected Created settlement, got {other:?}"),
    };
    assert_eq!(
        target,
        SessionRef {
            endpoint: binding.endpoint.clone(),
            session_id: "rev01-session-1".to_owned().try_into().expect("sid"),
        }
    );

    // Run a prompt whose agent emits a session-scoped form ask and finishes cleanly.
    let prompt_op = OperationId::try_from("019f0000-0000-7000-8000-00000000ef11".to_owned())
        .expect("prompt op");
    supervisor
        .prompt(ConversationPromptRequest {
            operation_id: prompt_op.clone(),
            target: target.clone(),
            generation: Some(binding.generation.clone()),
            requested_by: caller.clone(),
            approver: caller.clone(),
            delivery: MessageDelivery::Auto,
            input_id: None,
            prompt: MessageContent::HumanUser {
                text: MessageText::try_from("trigger form".to_owned()).expect("text"),
            },
        })
        .await
        .expect("prompt");
    let _prompt_done = supervisor
        .wait(wait_req(prompt_op))
        .await
        .expect("prompt ok");

    // Wait for the live form approval to appear Waiting on real Central.
    let mut person = signin.client();
    let mut wait_id = None;
    for _ in 0..256 {
        let ApprovalListReply::Page { items, .. } = person
            .list_approvals(ApprovalListFilter::Waiting {})
            .await
            .expect("list");
        if let Some(first) = items.first() {
            wait_id = Some(first.request_id().clone());
            break;
        }
        tokio::task::yield_now().await;
    }
    let wait_id = wait_id.expect("form wait must be raised to real Central");

    // 1. Production close REFUSED by provider (CloseOutcome::RefusedLive):
    // approval MUST stay Waiting on real Central and session MUST remain bound!
    let refused_close_op = OperationId::try_from("019f0000-0000-7000-8000-00000000ef12".to_owned())
        .expect("close 1 op");
    supervisor
        .close(ConversationCloseRequest {
            operation_id: refused_close_op.clone(),
            target: target.clone(),
            generation: Some(binding.generation.clone()),
            requested_by: caller.clone(),
            approver: caller.clone(),
        })
        .await
        .expect("close 1 admitted");
    let close_err = supervisor
        .wait(wait_req(refused_close_op))
        .await
        .expect_err("refused close must fail");
    assert_eq!(
        close_err.kind,
        ConversationOperationFailureKind::ProviderRejected
    );
    let view_after_refusal = match person
        .read_approval(wait_id.clone())
        .await
        .expect("read after refusal")
    {
        ApprovalReadReply::Request { view } => view,
        ApprovalReadReply::NotVisible {} => panic!("approval must remain visible"),
    };
    let wire_after_refusal = serde_json::to_value(&view_after_refusal).expect("json");
    assert_eq!(
        wire_after_refusal["state"]["kind"], "waiting",
        "refused close must NEVER end a live approval on Central: {wire_after_refusal}"
    );

    // 1b. Delayed/stale close for an older (incarnation, generation) MUST NOT end the current
    // live generation's approval and MUST NOT retire its active binding!
    let endpoint_binding = supervisor
        .controller
        .test_state()
        .for_session(&target)
        .expect("endpoint binding");
    let live_snapshot = endpoint_binding
        .owners
        .existing(&target)
        .expect("live owner")
        .snapshots()
        .borrow()
        .clone();
    let live_incarnation = live_snapshot.owner.incarnation;
    let provider_session_machines::session_lifecycle_machine::SessionLifecycle::Live {
        generation: live_generation,
    } = live_snapshot.lifecycle
    else {
        panic!("expected live session before confirmed close");
    };
    let stale_incarnation =
        provider_session_machines::session_owner::OwnerIncarnation(uuid::Uuid::from_u128(0xDEAD));
    let stale_generation = provider_session_machines::SessionGeneration::from_number(999);
    assert!(
        !endpoint_binding.owners.simulate_stale_run_close_for_test(
            &target,
            stale_incarnation,
            live_generation,
        ),
        "stale incarnation close must NEVER retire the live successor binding"
    );
    assert!(
        !endpoint_binding.owners.simulate_stale_run_close_for_test(
            &target,
            live_incarnation,
            stale_generation,
        ),
        "stale generation close must NEVER retire the live successor binding"
    );
    let view_after_stale = match person
        .read_approval(wait_id.clone())
        .await
        .expect("read after stale close")
    {
        ApprovalReadReply::Request { view } => view,
        ApprovalReadReply::NotVisible {} => {
            panic!("approval must remain visible after stale close")
        }
    };
    let wire_after_stale = serde_json::to_value(&view_after_stale).expect("json");
    assert_eq!(
        wire_after_stale["state"]["kind"], "waiting",
        "delayed close for older run must NEVER end live successor approval: {wire_after_stale}"
    );

    // 2. Production close CONFIRMED by provider (CloseOutcome::Confirmed):
    // authoritative SessionOwnerTask transition MUST emit exact-generation SessionClosed,
    // record owed Stop on real Central, and retire ONLY that closing generation's binding!
    let confirmed_close_op =
        OperationId::try_from("019f0000-0000-7000-8000-00000000ef13".to_owned())
            .expect("close 2 op");
    supervisor
        .close(ConversationCloseRequest {
            operation_id: confirmed_close_op.clone(),
            target: target.clone(),
            generation: Some(binding.generation.clone()),
            requested_by: caller.clone(),
            approver: caller,
        })
        .await
        .expect("close 2 admitted");
    let closed = supervisor
        .wait(wait_req(confirmed_close_op))
        .await
        .expect("confirmed close succeeds");
    assert!(matches!(
        closed.output,
        ConversationOperationWaitOutput::Available {
            settlement: ConversationOperationSettlement::Closed {
                router_closed: false,
                ..
            }
        }
    ));

    let mut ended_wire = None;
    for _ in 0..256 {
        let ApprovalReadReply::Request { view } = person
            .read_approval(wait_id.clone())
            .await
            .expect("read after close")
        else {
            panic!("approval must remain readable");
        };
        let wire = serde_json::to_value(&view).expect("json");
        if wire["state"]["kind"] == "ended" {
            ended_wire = Some(wire);
            break;
        }
        tokio::task::yield_now().await;
    }
    let ended_wire = ended_wire.expect("confirmed close must record owed Stop on Central");
    assert_eq!(ended_wire["state"]["ending"]["kind"], "standing");
    assert_eq!(ended_wire["state"]["ending"]["ending"]["kind"], "cancelled");
    assert_eq!(
        ended_wire["state"]["ending"]["ending"]["reason"]["kind"],
        "stopped"
    );
    assert_eq!(
        ended_wire["state"]["ending"]["ending"]["reason"]["cause"],
        "sessionClosed"
    );
    // Authoritative confirmed close already retired the closing generation's binding.
    assert!(
        !endpoint_binding.owners.simulate_stale_run_close_for_test(
            &target,
            live_incarnation,
            live_generation,
        ),
        "closing generation binding must already be retired after confirmed close"
    );

    let diagnostics = host_root.path().join("close-fixture-error");
    assert!(
        !diagnostics.exists(),
        "fixture error: {}",
        std::fs::read_to_string(diagnostics).unwrap_or_default()
    );

    drop(person);
    supervisor.shutdown().await.expect("shutdown");
    signin.close().await;
    assert_eq!(mac.system.close().await, CloseReport::Closed);
    central.close().await.expect("central close");
}
