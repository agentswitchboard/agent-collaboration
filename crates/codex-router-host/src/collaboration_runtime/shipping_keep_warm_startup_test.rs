#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Exercises the real shipping `CollaborationRuntime` production composition for
//! prompt-cache keep-warm: `startup_composition` -> `compose_provider_cache_warms`
//! -> `message_startup` -> `/mcp/coordination` (`keep_warm_set` / `keep_warm_effective`)
//! -> real Tokio Central -> `CentralKeepWarmPolicyResolver` -> `ProviderCacheWarm`
//! -> `SupervisorWarmPromptSubmitter` -> real Cursor ACP fixture on one `ManualClock`.

use std::{path::Path, sync::Arc, time::Duration};

use central_link_protocol::session_lifecycle_rpc::RegisterFleetSessionRpc;
use codex_router_secret_store::{
    data_key_custody::KeychainDataKeyCustody,
    session_secret_sealer::{SessionSecret, SessionSecretContext, SessionSecretSealer},
};
use collaboration_central_conformance::session_link_scenarios::SESSION_WORKSPACE;
use collaboration_central_tokio::test_support::{MachineLinkFixture, start_session_link_fixture};
use collaboration_client::CollaborationClient;
use collaboration_contracts::ProviderConversationBackend;
use collaboration_protocol::{
    ConversationLoadRequest, ConversationOperationSettlement, ConversationOperationWaitOutput,
    ConversationOperationWaitRequest, EndpointRef, OperationId, ProviderKind,
    ProviderRequestedPolicy, RouterAccess, SessionRef,
};
use collaboration_runtime::provider_cache_warm::{WarmModelFence, confirmed_session_model};
use fleet_identity_protocol::{RegisterFleetSession, RegisterFleetSessionReply};
use provider_session_machines::session_setting_machine::SettingValueId;
use router_clock::{ClockNow, ManualClock, RuntimeClock};
use serde_json::{Value, json};
use session_event_model::{InputId, PromptContent, ProviderSubmission, ProviderTurnInput};
use switchboard_central_link::DialAddress;
use switchboard_coordination_ports::keep_warm_tools::{
    CentralSessionId, EffectiveKeepWarmView, HarnessKind, KeepWarmEffectiveArguments,
    KeepWarmEffectiveOutput, KeepWarmPolicyInput, KeepWarmPolicyWire, KeepWarmScopeInput,
    KeepWarmSetArguments, KeepWarmSetOutput, KeepWarmSourceWire, KeepWarmToolRefusal,
    KeepWarmToolResult, MessageCallerRefusal,
};
use switchboard_message_system::{
    CentralWorkOutcome, CentralWorkPort, test_support::EnrolledFixtureMac,
};
use switchboard_session_store::ProviderOperationStore;
use switchboard_session_store_contracts::{
    ProviderRegistrationAttachment, ProviderRegistrationCreator, ProviderRegistrationLaunch,
    ProviderSessionBinding, ProviderSessionRecord, StoredHarness, StoredSessionKind,
};

use super::super::{CollaborationRuntime, message_startup::HostMessageSystemFixture};
use super::persisted_wake_startup::test_session_key_custody;
use super::{HostMessageStartup, start_host_with_providers};
use crate::{
    ExternalProviderLaunchBinding, ExternalProviderStartup, ProviderPromptContentsRequest,
    external_provider_supervisor::PromptBusyPolicy, provider_cache_warm::WARM_PROMPT_TEXT,
};

const CURSOR_SESSION: &str = "7c812071-b4ec-46ab-91db-d508943516a9";

include!("cursor_warm_journey_test.rs");

async fn refuses_a_warm_prompt_authorized_for_another_model(
    supervisor: &Arc<crate::ExternalProviderSupervisor>,
    session: &ProviderSessionRecord,
    warm_wire: &Path,
) {
    // Arrange: the live owner confirms the fixture's starting model.
    let owner = supervisor
        .session_owner_for(&session.target)
        .unwrap_or_else(|_| panic!("loaded cursor owner missing"));
    let snapshot = owner.snapshots().borrow().clone();
    let provider_session_machines::session_lifecycle_machine::SessionLifecycle::Live { generation } =
        snapshot.lifecycle
    else {
        panic!("expected live cursor session");
    };
    assert_eq!(
        confirmed_session_model(&snapshot.settings),
        Some(SettingValueId("fixture-a".to_owned())),
        "the owner confirms the fixture's starting model"
    );
    let request = ProviderPromptContentsRequest {
        operation_id: OperationId::generate(),
        input_id: InputId::generate(),
        target: session.target.clone(),
        requested_by: session.created_by.clone(),
        approver: session.approver.clone(),
        input: ProviderTurnInput::Prompt(ProviderSubmission::plain(vec![
            PromptContent::text(WARM_PROMPT_TEXT.to_owned())
                .unwrap_or_else(|error| panic!("fixture: {error:?}")),
        ])),
        busy: PromptBusyPolicy::RefuseBusy,
    };

    // Act: a prompt Central authorized for the other model.
    let acceptance = supervisor
        .submit_warm_owner_prompt(
            request,
            crate::provider_cache_warm::WarmRun {
                owner_seq: 1,
                owner: snapshot.owner,
                generation,
            },
            tokio_util::sync::CancellationToken::new(),
            WarmModelFence::Authorized(Some(SettingValueId("fixture-b".to_owned()))),
        )
        .await;

    // Assert: unsent, and nothing reached the Cursor ACP process.
    assert!(
        matches!(
            acceptance,
            Ok(crate::session_owner_calls::InputAcceptance::Unsent { .. })
        ),
        "a warm prompt for a model the owner no longer confirms is unsent: {acceptance:?}"
    );
    assert_eq!(warm_prompts_on_wire(warm_wire).await, 0);
}

/// The warm prompts the Cursor ACP fixture has recorded so far.
async fn warm_prompts_on_wire(warm_wire: &Path) -> usize {
    let Ok(bytes) = tokio::fs::read(warm_wire).await else {
        return 0;
    };
    let Ok(frames) = serde_json::from_slice::<Vec<Value>>(&bytes) else {
        return 0;
    };
    frames
        .iter()
        .filter(|frame| {
            frame
                .pointer("/params/prompt")
                .and_then(Value::as_array)
                .is_some_and(|parts| {
                    parts.iter().any(|part| {
                        part.get("text").and_then(Value::as_str) == Some(WARM_PROMPT_TEXT)
                    })
                })
        })
        .count()
}

async fn enroll_mac(
    central: &MachineLinkFixture,
    parent: &Path,
    clock: Arc<ManualClock>,
) -> EnrolledFixtureMac {
    EnrolledFixtureMac::enroll(
        parent,
        CURSOR_SESSION,
        clock,
        central
            .organization_id
            .as_str()
            .parse()
            .unwrap_or_else(|error| panic!("fixture: {error:?}")),
        |machine| async move {
            let (enrollment, bearer) = central
                .grant_machine(machine.as_str(), "019f0000-0000-7000-8000-00000000d921")
                .await
                .unwrap_or_else(|error| panic!("fixture: {error:?}"));
            central
                .allow_session_workspace(machine.as_str())
                .await
                .unwrap_or_else(|error| panic!("fixture: {error:?}"));
            (
                enrollment
                    .parse()
                    .unwrap_or_else(|error| panic!("fixture: {error:?}")),
                switchboard_machine_enrollment::SecretValue::new(bearer)
                    .unwrap_or_else(|| panic!("missing fixture secret")),
            )
        },
    )
    .await
}

async fn register_and_persist_cursor(
    root: &Path,
    calls: CentralWorkPort,
    clock: &dyn RuntimeClock,
    custody: &KeychainDataKeyCustody,
    session: &ProviderSessionRecord,
) -> CentralSessionId {
    let link = calls
        .registered_link()
        .unwrap_or_else(|error| panic!("fixture: {error:?}"));
    let enrollment = link.enrollment();
    let request: RegisterFleetSession = serde_json::from_value(json!({
        "agentSessionId": CURSOR_SESSION,
        "workspaceId": SESSION_WORKSPACE,
        "agentProgram": "cursor",
        "sessionKind": {"kind": "ordinary"},
        "creator": {"kind": "routerOperator"},
        "mode": {"kind": "initial"},
    }))
    .unwrap_or_else(|error| panic!("fixture: {error:?}"));
    let CentralWorkOutcome::Answered(RegisterFleetSessionReply::Registered {
        central_session_id,
        secret,
        ..
    }) = calls
        .call_on::<RegisterFleetSessionRpc>(
            &link,
            enrollment.organization_id.clone(),
            request,
            clock.monotonic_now().after(Duration::from_secs(10)),
        )
        .await
    else {
        panic!("Central must register Cursor session");
    };
    let attachment = ProviderRegistrationAttachment {
        machine_id: enrollment.machine_id.clone(),
        enrollment_id: enrollment
            .enrollment_id
            .as_str()
            .parse()
            .unwrap_or_else(|error| panic!("fixture: {error:?}")),
        organization_id: enrollment
            .organization_id
            .as_str()
            .parse()
            .unwrap_or_else(|error| panic!("fixture: {error:?}")),
        workspace_id: SESSION_WORKSPACE
            .parse()
            .unwrap_or_else(|error| panic!("fixture: {error:?}")),
    };
    let sealer = SessionSecretSealer::load(custody)
        .await
        .unwrap_or_else(|error| panic!("fixture: {error:?}"));
    let context = SessionSecretContext::new(
        attachment.machine_id.as_str(),
        attachment.enrollment_id.as_str(),
        CURSOR_SESSION,
        central_session_id.as_str(),
    )
    .unwrap_or_else(|error| panic!("fixture: {error:?}"));
    let sealed = sealer
        .seal(
            &context,
            &SessionSecret::copy_from(secret.expose_secret())
                .unwrap_or_else(|| panic!("missing fixture secret")),
        )
        .unwrap_or_else(|error| panic!("fixture: {error:?}"));
    let binding = ProviderSessionBinding::new(central_session_id.clone());
    let mut credentials = switchboard_credentials_store::CredentialsStore::open_in_directory(root)
        .await
        .unwrap_or_else(|error| panic!("fixture: {error:?}"));
    let credential_write = switchboard_credentials_store::SessionCredentialWrite::new(
        central_session_id.clone(),
        attachment.machine_id.clone(),
        attachment.organization_id.as_str().to_owned(),
        attachment.enrollment_id.as_str().to_owned(),
        attachment.workspace_id.clone(),
        switchboard_credentials_store::StoredCredentialHarness::Cursor,
        String::from(session.target.endpoint.service_id.clone()),
        String::from(session.target.endpoint.endpoint_id.clone()),
        String::from(session.target.session_id.clone())
            .try_into()
            .unwrap_or_else(|error| panic!("fixture: {error:?}")),
        sealed,
    )
    .unwrap_or_else(|error| panic!("fixture: {error:?}"));
    credentials
        .save_session_credential(&credential_write, session.updated_at_ms)
        .await
        .unwrap_or_else(|error| panic!("fixture: {error:?}"));
    credentials
        .close()
        .await
        .unwrap_or_else(|error| panic!("fixture: {error:?}"));
    let mut store = ProviderOperationStore::open(&root.join("provider-operations.sqlite"))
        .await
        .unwrap_or_else(|error| panic!("fixture: {error:?}"));
    let launch = ProviderRegistrationLaunch {
        central_grant_origin: false,
        agent_program: StoredHarness::Cursor,
        session_kind: StoredSessionKind::Ordinary {},
        creator: ProviderRegistrationCreator::RouterOperator,
    };
    store
        .record_provider_launch(session, &attachment, &launch)
        .await
        .unwrap_or_else(|error| panic!("fixture: {error:?}"));
    store
        .save_provider_registration(
            &session.target,
            &attachment,
            &binding,
            session.updated_at_ms,
        )
        .await
        .unwrap_or_else(|error| panic!("fixture: {error:?}"));
    store
        .close()
        .await
        .unwrap_or_else(|error| panic!("fixture: {error:?}"));
    central_session_id
}

fn scripted_cursor_provider(warm_wire: &Path) -> ExternalProviderStartup {
    let binding = ExternalProviderLaunchBinding::cursor(
        node_test_fixture::node_executable().unwrap_or_else(|error| panic!("Node: {error:?}")),
        vec![
            node_test_fixture::fixture_program("cursor-settings-agent.ts")
                .display()
                .to_string(),
            "reactive".to_owned(),
            warm_wire.display().to_string(),
        ],
    )
    .unwrap_or_else(|error| panic!("fixture: {error:?}"));
    ExternalProviderStartup::Launch(Box::new(binding))
}

/// The Cursor fixture agent must have started and still be bound before the test loads it.
/// When it is not, the Host published why (its launch or initialize failure, or the binding's
/// retirement); that reason is the failure, not a later `NotFound` at the load.
async fn assert_cursor_binding_started(
    runtime: &CollaborationRuntime,
    session: &ProviderSessionRecord,
    root: &Path,
    clock: Arc<ManualClock>,
) {
    let supervisor = runtime
        .external_provider_supervisor
        .as_ref()
        .unwrap_or_else(|| panic!("fixture missing"));
    if supervisor.has_binding(&session.target.endpoint) {
        return;
    }
    let reader = CollaborationClient::connect_fixture(root, CURSOR_SESSION, clock)
        .await
        .unwrap_or_else(|error| panic!("fixture: {error:?}"));
    let published = reader
        .list_endpoints()
        .await
        .unwrap_or_else(|error| panic!("fixture: {error:?}"))
        .endpoints
        .into_iter()
        .find(|description| description.endpoint == session.target.endpoint)
        .map(|description| description.availability);
    assert!(
        supervisor.has_binding(&session.target.endpoint),
        "the Cursor fixture agent is not bound; the Host published: {published:?}"
    );
}

async fn load_cursor_provider(runtime: &CollaborationRuntime, session: &ProviderSessionRecord) {
    let store = runtime
        .provider_store
        .as_ref()
        .unwrap_or_else(|| panic!("fixture missing"));
    loop {
        if store
            .lock()
            .await
            .session_record(&session.target)
            .await
            .unwrap_or_else(|error| panic!("fixture: {error:?}"))
            .is_some()
        {
            break;
        }
        tokio::task::yield_now().await;
    }
    let supervisor = runtime
        .external_provider_supervisor
        .as_ref()
        .unwrap_or_else(|| panic!("fixture missing"));
    let op = OperationId::generate();
    supervisor
        .load(ConversationLoadRequest {
            operation_id: op.clone(),
            target: session.target.clone(),
            generation: None,
            working_directory: session.working_directory.clone(),
            requested_by: session.created_by.clone(),
            approver: session.approver.clone(),
            requested_policy: session.requested_policy.clone(),
        })
        .await
        .unwrap_or_else(|error| panic!("fixture: {error:?}"));
    let loaded = supervisor
        .wait(ConversationOperationWaitRequest {
            operation_id: op,
            timeout_seconds: 10
                .try_into()
                .unwrap_or_else(|error| panic!("fixture: {error:?}")),
        })
        .await
        .unwrap_or_else(|error| panic!("fixture: {error:?}"));
    assert!(matches!(
        loaded.output,
        ConversationOperationWaitOutput::Available {
            settlement: ConversationOperationSettlement::Loaded { .. },
        }
    ));
}
