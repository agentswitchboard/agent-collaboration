//! Host admission and provider settings through the conversation entry.

use std::{os::unix::fs::DirBuilderExt as _, path::Path, sync::Arc, time::Duration};

use central_link_protocol::session_lifecycle_rpc::EndedSessionsSinceRpc;
use codex_router_secret_store::data_key_custody::{
    KeychainAccess, KeychainAccessError, KeychainDataKeyCustody,
};
use collaboration_central_conformance::session_link_scenarios::session_mutation_records;
use collaboration_central_tokio::test_support::start_session_link_fixture;
use collaboration_protocol::{
    ConversationCreateRequest, ConversationOperationFailureKind, ConversationOperationFailureStage,
    EndpointId, OperationId, ProviderBindingIdentity, ProviderIdentity, ProviderKind,
    ProviderOperationEffect, ProviderRequestedPolicy, ProviderRequestedSettings, RouterAccess,
};
use collaboration_service::{
    ApplicationFixture,
    collaboration_application::{CollaborationApplication, ConversationFailure},
};
use fleet_identity_protocol::EndedSessionsSince;
use router_clock::ManualClock;
use sqlx::{Connection as _, SqliteConnection, sqlite::SqliteConnectOptions};
use switchboard_machine_enrollment::{
    ConditionalWrite, CredentialStore as _, EnrollmentEnd, EnrollmentMetadata, SecretValue,
};
use switchboard_machine_enrollment_store::test_support::open_fixture_store;
use switchboard_message_system::{
    CentralWorkOutcome, CloseReport, MessageRoots, MessageSystem, MessageSystemStatus,
    test_support::{EPOCH, EnrolledFixtureMac, KnownRecipient, RecordCustody, metadata_reread},
};
use switchboard_session_store::ProviderOperationStore;
use tokio::sync::{Mutex, mpsc};

pub(super) struct HostConversationFixture {
    pub(super) application: CollaborationApplication,
    pub(super) supervisor: Arc<crate::ExternalProviderSupervisor>,
    pub(super) store: Arc<Mutex<ProviderOperationStore>>,
    pub(super) binding: ProviderBindingIdentity,
}

include!("conversation_fixture_setup_test.rs");

#[tokio::test]
async fn managed_start_through_conversation_entry_refuses_before_operation_admission() {
    let root = tempfile::tempdir().unwrap();
    let clock = crate::external_provider_runtime::acp_scripted_fixture::manual_clock();
    let (events, _received) = mpsc::unbounded_channel();
    let state = root.path().join("machine");
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&state)
        .unwrap();
    let system = MessageSystem::start(
        MessageRoots::new(state, root.path().join("secrets")),
        clock.clone(),
        Arc::new(KnownRecipient("fixture-caller".parse().unwrap())),
        switchboard_message_system::test_support::events_without_reads(Arc::new(RecordCustody(
            events,
        ))),
    );
    assert_eq!(
        system
            .status()
            .wait_for(|sample| sample.status != MessageSystemStatus::Starting)
            .await
            .unwrap()
            .status,
        MessageSystemStatus::NotEnrolled,
    );
    let host = HostConversationFixture::start(
        root.path(),
        &system,
        clock,
        fixture_session_key_custody(root.path()),
    )
    .await;
    host.assert_refusal(
        root.path(),
        super::super::tests::requester().into(),
        ConversationOperationFailureKind::Unavailable,
        "enroll this Mac",
    )
    .await;
    host.assert_no_session_new_or_rows(root.path()).await;
    assert_eq!(system.close().await, CloseReport::Closed);
}

#[tokio::test]
async fn enrolled_host_refuses_unproven_start_then_refuses_offline_and_ended_starts() {
    let clock = Arc::new(ManualClock::new(EPOCH.parse().unwrap()));
    let mut central = start_session_link_fixture(clock.clone()).await.unwrap();
    let central_ref = &central;
    let enrolled = EnrolledFixtureMac::enroll(
        central.root_path(),
        "host-start-refusal",
        clock.clone(),
        central.organization_id.as_str().parse().unwrap(),
        |machine| async move {
            let (enrollment, token) = central_ref
                .grant_machine(machine.as_str(), "019f0000-0000-7000-8000-00000000cf02")
                .await
                .unwrap();
            (
                enrollment.parse().unwrap(),
                SecretValue::new(token).unwrap(),
            )
        },
    )
    .await;
    central
        .allow_session_workspace(enrolled.address.machine_id.as_str())
        .await
        .unwrap();
    let upstream_url = central
        .url(central.organization_id.as_str())
        .replacen("http://", "ws://", 1);
    let (tap_address, wire_tap) =
        start_register_wire_tap(upstream_url, central.organization_id.as_str(), None).await;
    let mac = enrolled
        .start(
            tap_address,
            clock.clone(),
            Arc::new(KnownRecipient(enrolled.address.session_id.clone())),
            None,
        )
        .await;
    let host = HostConversationFixture::start(
        enrolled.root(),
        &mac.system,
        clock.clone(),
        fixture_session_key_custody(enrolled.root()),
    )
    .await;
    let port = mac.system.central_calls();
    let healthy = port.registered_link().unwrap();

    let claimed_operator = ProviderIdentity::Human {
        human_id: "fixture-owner".to_owned().try_into().unwrap(),
    };
    for claimed_actor in [
        claimed_operator.clone(),
        super::super::tests::requester().into(),
    ] {
        host.assert_refusal(
            enrolled.root(),
            claimed_actor,
            ConversationOperationFailureKind::AuthenticationRequired,
            "no Central authorization for the exact caller and request",
        )
        .await;
    }

    // This read crosses the same physical writer after the refusal. Its real
    // answer proves the tap was running on a usable, registered connection.
    let permit = port
        .subscribe_registered_link()
        .next_reconnect()
        .await
        .unwrap();
    assert_eq!(permit.link(), &healthy);
    let readback = port
        .catch_up::<EndedSessionsSinceRpc>(
            &permit,
            healthy.enrollment().organization_id.clone(),
            EndedSessionsSince {
                since: "2000-01-01T00:00:00.000Z".to_owned().try_into().unwrap(),
                after: None,
                limit: Default::default(),
            },
            Duration::from_secs(5),
        )
        .await;
    assert!(matches!(readback, CentralWorkOutcome::Answered(page) if page.sessions.is_empty()));

    central.interrupt_link().await.unwrap();
    let mut status = mac.system.status();
    status
        .wait_for(|sample| sample.status == MessageSystemStatus::Connecting)
        .await
        .unwrap();
    host.assert_refusal(
        enrolled.root(),
        claimed_operator.clone(),
        ConversationOperationFailureKind::Unavailable,
        "Central's enrolled link is not ready",
    )
    .await;

    let enrollment_store =
        open_fixture_store(enrolled.root(), enrolled.address.machine_id.clone(), clock).await;
    let EnrollmentMetadata::Active { generation, .. } =
        enrollment_store.read_metadata().await.unwrap()
    else {
        panic!("disconnecting the carrier must leave the enrollment active");
    };
    assert_eq!(
        enrollment_store
            .remove(generation, EnrollmentEnd::Revoked)
            .await
            .unwrap(),
        ConditionalWrite::Applied
    );
    enrollment_store.request_close();
    assert!(enrollment_store.join().await.unwrap().outcome.is_ok());
    assert!(metadata_reread(&mac.system)());
    status
        .wait_for(|sample| sample.status == MessageSystemStatus::EnrollmentEnded)
        .await
        .unwrap();
    host.assert_refusal(
        enrolled.root(),
        claimed_operator,
        ConversationOperationFailureKind::Unavailable,
        "this Mac's enrollment ended; enroll again",
    )
    .await;

    host.assert_no_session_new_or_rows(enrolled.root()).await;
    assert_eq!(mac.system.close().await, CloseReport::Closed);
    let frames = wire_tap.await.unwrap();
    assert_eq!(frames.register_run, 1);
    assert_eq!(frames.ended_since, 1);
    assert_eq!(frames.register_session, 0);
    assert_eq!(frames.end_session, 0);
    let central_runtime = central
        .host
        .central(&central.organization_id)
        .await
        .unwrap();
    let records = central_runtime
        .runtime()
        .statement_host()
        .read(session_mutation_records())
        .await
        .unwrap();
    assert!(
        records.rows.is_empty(),
        "a refused start reached the Central session store"
    );
    central.close().await.unwrap();
}

#[path = "provider_conversation_reconnect_test.rs"]
mod reconnect;

#[path = "managed_live_save_resolution_test.rs"]
mod live_save_resolution;

#[path = "managed_startup_save_resolution_test.rs"]
mod startup_save_resolution;

pub(super) use reconnect::{
    RegisterReplyHold, start_cut_before_register_wire_tap, start_register_wire_tap,
};

pub(super) fn fixture_session_key_custody(router_root: &Path) -> KeychainDataKeyCustody {
    KeychainDataKeyCustody::with_keychain(router_root.join("secrets"), Arc::new(EnrolledFixtureKey))
}

struct EnrolledFixtureKey;

impl KeychainAccess for EnrolledFixtureKey {
    fn read_secret(&self, _: &str, _: &str) -> Result<Option<Vec<u8>>, KeychainAccessError> {
        // The enrollment fixture seals its row with this same key.
        Ok(Some(vec![0x71; 32]))
    }

    fn add_secret(&self, _: &str, _: &str, _: &[u8]) -> Result<(), KeychainAccessError> {
        Err(KeychainAccessError::Unavailable)
    }
}

/// Oracle: R3 — start and show give the requested mode, the agent's actual
/// mode and why they differ; Claude's auto stands in as acceptEdits.
#[tokio::test]
async fn start_and_show_report_requested_and_actual_mode_with_the_reason() {
    use crate::external_provider_supervisor::ExternalProviderSupervisor;
    use collaboration_contracts::ProviderConversationBackend;
    use collaboration_protocol::{
        ConversationCreateRequest, ConversationOperationSettlement,
        ConversationOperationWaitOutput, ConversationOperationWaitRequest, OperationId,
        PositiveSeconds, ProviderModeReason, ProviderRequestedPolicy, ProviderRequestedSettings,
        ProviderSessionInspectRequest, ProviderWorkingDirectory, RouterAccess,
    };

    let root = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(root.path()).unwrap();
    let project = base.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let clock = crate::external_provider_runtime::acp_scripted_fixture::manual_clock();
    let runtime = crate::ExternalProviderRuntime::initialize(
        crate::external_provider_runtime::acp_scripted_fixture::launch_fixture_agent(
            "permission-mode-agent.ts",
            vec![
                base.join("receipt.json").display().to_string(),
                "claude".to_owned(),
                "grants-directories".to_owned(),
            ],
        ),
        std::sync::Arc::new(acp_provider_adapters::ClaudeAcpBehavior::new(
            acp_provider_adapters::ClaudeSkillSource::Annotated,
        )),
        clock.clone(),
    )
    .await
    .unwrap();
    let store =
        switchboard_session_store::ProviderOperationStore::open(&base.join("operations.sqlite"))
            .await
            .unwrap();
    let binding = crate::external_provider_supervisor::tests::binding();
    let requester = crate::external_provider_supervisor::tests::requester();
    let backend = ExternalProviderSupervisor::new_with_hub(
        vec![runtime.into_binding(binding.clone())],
        std::sync::Arc::new(tokio::sync::Mutex::new(store)),
        None,
        Some(crate::provider_session_scratch::provider_scratch_preparer(
            base.join("scratch"),
            clock.clone(),
        )),
        clock,
    )
    .unwrap();
    for (requested, actual, reason) in [
        (Some("auto"), "auto", None::<ProviderModeReason>),
        (Some("plan"), "plan", None),
    ] {
        let operation_id = OperationId::generate();
        backend
            .create(ConversationCreateRequest {
                session_kind: None,
                work_roots: Vec::new(),
                settings: requested.map(|mode: &str| ProviderRequestedSettings {
                    mode: Some(mode.to_owned()),
                    ..ProviderRequestedSettings::default()
                }),
                operation_id: operation_id.clone(),
                endpoint: binding.endpoint.clone(),
                generation: None,
                working_directory: ProviderWorkingDirectory::try_from(
                    project.display().to_string(),
                )
                .unwrap(),
                created_by: requester.clone().into(),
                approver: requester.clone().into(),
                requested_policy: ProviderRequestedPolicy {
                    access: RouterAccess::WorkspaceWrite,
                },

                target_machine_id: None,
                full_access_approval_id: None,
            })
            .await
            .unwrap();
        let settled = backend
            .wait(ConversationOperationWaitRequest {
                operation_id,
                timeout_seconds: PositiveSeconds::try_from(30).unwrap(),
            })
            .await
            .unwrap();
        let ConversationOperationWaitOutput::Available {
            settlement:
                ConversationOperationSettlement::Created {
                    target,
                    effective_settings,
                },
        } = settled.output
        else {
            panic!("{:?}", settled.output);
        };
        assert_eq!(
            backend
                .controller
                .test_state()
                .catalog_writes
                .load(std::sync::atomic::Ordering::Relaxed),
            backend
                .controller
                .test_state()
                .settings_catalogs
                .lock()
                .await
                .len()
        );
        assert!(
            backend
                .controller
                .test_state()
                .settings_catalogs
                .lock()
                .await
                .contains_key(&target)
        );
        assert_eq!(effective_settings.mode.as_deref(), Some(actual));
        assert_eq!(effective_settings.requested_mode.as_deref(), requested);
        assert_eq!(effective_settings.mode_reason, reason);
        let shown = backend
            .inspect_session(ProviderSessionInspectRequest {
                target: target.clone(),
            })
            .await
            .unwrap();
        assert_eq!(
            shown
                .settings_catalog
                .and_then(|catalog| catalog.current_mode)
                .as_deref(),
            Some(actual)
        );
        assert_eq!(shown.requested_mode.as_deref(), requested);
        assert_eq!(shown.mode_reason, reason);
    }
    backend.shutdown().await.unwrap();
}
