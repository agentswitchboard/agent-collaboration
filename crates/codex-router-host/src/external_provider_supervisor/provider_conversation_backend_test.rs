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
use router_clock::{ManualClock, RuntimeClock};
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

impl HostConversationFixture {
    pub(super) async fn start(
        root: &Path,
        system: &MessageSystem,
        clock: Arc<ManualClock>,
        custody: KeychainDataKeyCustody,
    ) -> Self {
        let launch = crate::external_provider_runtime::acp_scripted_fixture::launch_fixture_agent(
            "permission-mode-agent.ts",
            vec![
                root.join("provider.json").display().to_string(),
                "claude".to_owned(),
                "grants-directories".to_owned(),
            ],
        );
        Self::start_with_launch(root, system, clock, custody, launch).await
    }

    pub(super) async fn start_with_launch(
        root: &Path,
        system: &MessageSystem,
        clock: Arc<ManualClock>,
        custody: KeychainDataKeyCustody,
        launch: crate::ExternalProviderLaunch,
    ) -> Self {
        Self::start_with_provider(
            root,
            system,
            clock,
            custody,
            launch,
            Arc::new(acp_provider_adapters::ClaudeAcpBehavior::new(
                acp_provider_adapters::ClaudeSkillSource::Annotated,
            )),
            "claude-local",
            ProviderKind::ClaudeCode,
        )
        .await
    }

    pub(super) async fn start_antigravity_with_launch(
        root: &Path,
        system: &MessageSystem,
        clock: Arc<ManualClock>,
        custody: KeychainDataKeyCustody,
        launch: crate::ExternalProviderLaunch,
    ) -> Self {
        Self::start_with_provider(
            root,
            system,
            clock,
            custody,
            launch,
            Arc::new(acp_provider_adapters::AntigravityAcpBehavior),
            "antigravity-local",
            ProviderKind::Antigravity,
        )
        .await
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Test fixture parameterizes provider kind, endpoint id, and launch behavior."
    )]
    async fn start_with_provider(
        root: &Path,
        system: &MessageSystem,
        clock: Arc<ManualClock>,
        custody: KeychainDataKeyCustody,
        launch: crate::ExternalProviderLaunch,
        behavior: Arc<dyn acp_client_runtime::ProviderBehavior>,
        endpoint_id: &str,
        provider_kind: ProviderKind,
    ) -> Self {
        let provider = crate::ExternalProviderRuntime::initialize(launch, behavior, clock.clone())
            .await
            .unwrap();
        let mut binding = super::super::tests::binding();
        binding.endpoint.endpoint_id = EndpointId::try_from(endpoint_id.to_owned()).unwrap();
        binding.runtime.provider = provider_kind;
        let store = Arc::new(Mutex::new(
            ProviderOperationStore::open(&root.join("provider.sqlite"))
                .await
                .unwrap(),
        ));
        let supervisor = Arc::new(
            crate::ExternalProviderSupervisor::new(
                vec![provider.into_binding(binding.clone())],
                store.clone(),
                clock.clone(),
            )
            .unwrap(),
        );
        let credentials = Arc::new(Mutex::new(
            switchboard_credentials_store::CredentialsStore::open_in_directory(root)
                .await
                .unwrap(),
        ));
        supervisor.require_central_start_authority(
            system.central_calls(),
            custody,
            credentials,
            root,
        );
        let application = ApplicationFixture::new(
            &String::from(binding.endpoint.service_id.clone()),
            &String::from(binding.generation.service_epoch.clone()),
        )
        .unwrap()
        .with_clock(clock)
        .with_provider_conversation_backend(supervisor.clone())
        .build();
        Self {
            application,
            supervisor,
            store,
            binding,
        }
    }

    async fn assert_refusal(
        &self,
        root: &Path,
        claimed_actor: ProviderIdentity,
        kind: ConversationOperationFailureKind,
        expected_message: &str,
    ) {
        let operation_id = OperationId::generate();
        let outcome = self
            .application
            .conversations()
            .conversation_create(ConversationCreateRequest {
                operation_id: operation_id.clone(),
                endpoint: self.binding.endpoint.clone(),
                generation: None,
                working_directory: root.display().to_string().try_into().unwrap(),
                created_by: claimed_actor.clone(),
                approver: claimed_actor,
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
            })
            .await;
        let Err(ConversationFailure::Operation(refusal)) = outcome else {
            panic!("expected a Host start refusal")
        };
        assert_eq!(refusal.kind, kind);
        assert_eq!(refusal.stage, ConversationOperationFailureStage::Validation);
        assert_eq!(refusal.effect, ProviderOperationEffect::None);
        assert!(String::from(refusal.message).contains(expected_message));
        assert!(
            self.store
                .lock()
                .await
                .inspect(&operation_id)
                .await
                .unwrap()
                .is_none(),
            "the refused operation was admitted",
        );
    }

    async fn assert_no_session_new_or_rows(self, root: &Path) {
        self.supervisor.shutdown().await.unwrap();
        assert!(
            !root.join("provider.json").exists(),
            "a refused start reached the scripted agent",
        );
        // Read the underlying store so this also observes hidden Launched rows.
        let mut readback = SqliteConnection::connect_with(
            &SqliteConnectOptions::new()
                .filename(root.join("provider.sqlite"))
                .read_only(true),
        )
        .await
        .unwrap();
        let operations: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM provider_operations")
            .fetch_one(&mut readback)
            .await
            .unwrap();
        let sessions: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM provider_session_records")
            .fetch_one(&mut readback)
            .await
            .unwrap();
        assert_eq!(operations, 0);
        assert_eq!(sessions, 0);
        readback.close().await.unwrap();
    }
}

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
    let readback = port
        .call_on::<EndedSessionsSinceRpc>(
            &healthy,
            healthy.enrollment().organization_id.clone(),
            EndedSessionsSince {
                since: "2000-01-01T00:00:00.000Z".to_owned().try_into().unwrap(),
                after: None,
                limit: Default::default(),
            },
            clock.monotonic_now().after(Duration::from_secs(5)),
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
