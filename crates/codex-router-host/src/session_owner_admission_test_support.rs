//! A bound supervisor with registration enforced, but no external provider process.

use super::StoreFixture;
use crate::{
    ExternalProviderBinding, ExternalProviderSupervisor,
    external_provider_supervisor::{
        ConnectionShutdown, HarnessConnection, HarnessConnectionTestSupport, PromptRefusal,
    },
    session_owner_door::SessionOwnerDoor,
    session_owner_lifecycle_reports::SessionHarnessProvider,
    session_owner_scripted_harness_test::harness_refusing_first_activation,
};
use codex_router_secret_store::{
    data_key_custody::KeychainDataKeyCustody, test_support::DeterministicTestKeychainAccess,
};
use collaboration_contracts::ProviderConversationBackend;
use collaboration_protocol::{
    ConversationCloseRequest, ConversationLoadRequest, ConversationOperationFailureKind,
    ConversationOperationFailureStage, ConversationPromptRequest, ConversationReopenRequest,
    MessageContent, MessageDelivery, OperationId, ProviderOperationEffect, ProviderRequestedPolicy,
    ProviderSettingName, ProviderSettingsFailureKind, ProviderSettingsSetRequest, RouterAccess,
    SessionRef,
};
use hegel::generators as gs;
use provider_session_machines::{ProviderSettingKind, session_owner::RequestFuture};
use session_event_model::{
    CapabilityReport, ExternalProviderApprovalRefusalReason, PreparedPrompt, ProviderTurnInput,
};
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use std::sync::Arc;
use switchboard_credentials_store::CredentialsStore;
use switchboard_message_system::{
    CloseReport, MessageRoots, MessageSystem,
    test_support::{KnownRecipient, RecordCustody, events_without_reads},
};
use tokio::sync::{Mutex, mpsc};
use tokio_util::{sync::CancellationToken, task::TaskTracker};

#[derive(Clone, Copy)]
pub(super) enum RequestKind {
    Prompt,
    Load,
    Close,
    Reopen,
    SettingsSet,
}

impl RequestKind {
    pub(super) fn draw(case: &hegel::TestCase) -> Self {
        match case.draw(gs::integers::<u8>().max_value(4)) {
            0 => Self::Prompt,
            1 => Self::Load,
            2 => Self::Close,
            3 => Self::Reopen,
            _ => Self::SettingsSet,
        }
    }

    pub(super) fn reach_label(self) -> &'static str {
        match self {
            Self::Prompt => "unknown_prompt_refused",
            Self::Load => "unknown_load_refused",
            Self::Close => "unknown_close_refused",
            Self::Reopen => "unknown_reopen_refused",
            Self::SettingsSet => "unknown_settings_set_refused",
        }
    }
}

pub(super) struct AdmissionFixture {
    supervisor: ExternalProviderSupervisor,
    pub(super) door: Arc<SessionOwnerDoor>,
    messages: MessageSystem,
}

impl ExternalProviderBinding {
    pub(crate) fn for_fixture_door(
        fixture: &StoreFixture<router_clock::ManualClock>,
        owner_door_slot: crate::external_provider_supervisor::FixtureOwnerDoorSlot,
        shutdown_started: CancellationToken,
        shutdown_release: CancellationToken,
        shutdown_finished: CancellationToken,
    ) -> Self {
        Self::new(
            fixture.binding.clone(),
            Arc::new(AdmissionConnection {
                shutdown_started,
                shutdown_release,
                shutdown_finished,
            }),
            CancellationToken::new(),
            Arc::default(),
            HarnessConnectionTestSupport {
                owner_door_slot,
                ..Default::default()
            },
            #[cfg(all(debug_assertions, unix, feature = "harness-work-observation"))]
            acp_client_runtime::work_call_observation::host_work_observation_sink(),
        )
    }
}

impl AdmissionFixture {
    pub(super) async fn start(fixture: &StoreFixture<router_clock::ManualClock>) -> Self {
        let root = fixture.path.parent().expect("fixture directory");
        let clock = fixture.clock.clone();
        let door_slot = Arc::new(std::sync::OnceLock::new());
        let release = CancellationToken::new();
        release.cancel();
        let binding = ExternalProviderBinding::for_fixture_door(
            fixture,
            door_slot.clone(),
            CancellationToken::new(),
            release,
            CancellationToken::new(),
        );
        let supervisor =
            ExternalProviderSupervisor::new(vec![binding], fixture.store.clone(), clock.clone())
                .expect("registered endpoint");
        let (events, _received) = mpsc::unbounded_channel();
        let machine = tempfile::tempdir_in(root).expect("private message system state");
        let secrets = root.join("secrets");
        let messages = MessageSystem::start(
            MessageRoots::new(machine.keep(), secrets.clone()),
            clock.clone(),
            Arc::new(KnownRecipient("fixture-caller".parse().unwrap())),
            events_without_reads(Arc::new(RecordCustody(events))),
        );
        let credentials = CredentialsStore::open_in_directory_with_clock(root, clock.as_ref())
            .await
            .expect("fixture credentials");
        supervisor.require_central_start_authority(
            fixture.store.clone(),
            messages.central_calls(),
            KeychainDataKeyCustody::with_keychain(
                secrets,
                Arc::new(DeterministicTestKeychainAccess),
            ),
            Arc::new(Mutex::new(credentials)),
            root,
        );
        assert!(supervisor.registration_slot().get().is_some());
        // Existing-operation replay skips fresh reservation. Seed the same durable
        // uncertainty state that a fresh admission would read before its first mark.
        supervisor.seed_binding_for_test(&fixture.binding).await;
        let door = door_slot
            .get()
            .expect("supervisor installed its owner door")
            .clone();
        Self {
            supervisor,
            door,
            messages,
        }
    }

    pub(super) async fn remove_record(
        &self,
        fixture: &StoreFixture<router_clock::ManualClock>,
        target: &SessionRef,
    ) {
        let removed = self.door.remove_address_for_test(target);
        let registry = self.door.registry_for_test();
        let (address, shutdown) = registry
            .remove_session_for_test(target)
            .expect("registered before removal");
        assert_eq!(address, removed.snapshots().borrow().owner);
        shutdown.cancel();
        assert!(self.door.existing(target).is_none());
        assert!(registry.session(target).is_none());
        let mut sqlite =
            SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&fixture.path))
                .await
                .expect("open existing fixture store");
        let deleted = sqlx::query(
            "DELETE FROM provider_session_records
             WHERE target_service_id=? AND target_endpoint_id=? AND target_session_id=?",
        )
        .bind(String::from(target.endpoint.service_id.clone()))
        .bind(String::from(target.endpoint.endpoint_id.clone()))
        .bind(String::from(target.session_id.clone()))
        .execute(&mut sqlite)
        .await
        .expect("remove exactly the prior setup");
        assert_eq!(deleted.rows_affected(), 1);
        sqlite.close().await.expect("close setup writer");
        assert!(
            fixture
                .store
                .lock()
                .await
                .session_record(target)
                .await
                .unwrap()
                .is_none()
        );
    }

    // Replay a durably admitted prompt. The supervisor checks registration before
    // looking up the operation, so this reaches admission without starting a turn.
    pub(super) async fn assert_known_prompt(&self, target: &SessionRef, operation_id: OperationId) {
        let resolved = self
            .supervisor
            .session_owner_for(target)
            .expect("known supervisor owner");
        assert!(Arc::ptr_eq(
            &resolved,
            &self.door.existing(target).expect("known door owner")
        ));
        let submission = self
            .supervisor
            .prompt(prompt_request(target, operation_id.clone()))
            .await
            .expect("known session passes supervisor admission");
        assert_eq!(
            submission.admission,
            collaboration_protocol::ConversationAdmissionState::Existing
        );
        assert_eq!(submission.operation.operation_id, operation_id);
        assert_eq!(submission.operation.target.as_ref(), Some(target));
        assert_eq!(
            submission.operation.operation,
            collaboration_protocol::ProviderOperationKind::ConversationPrompt
        );
    }

    pub(super) async fn assert_not_found(&self, target: &SessionRef, kind: RequestKind) {
        let actor = collaboration_protocol::ProviderIdentity::from(target.clone());
        let operation_id = OperationId::generate();
        let result = match kind {
            RequestKind::Prompt => {
                self.supervisor
                    .prompt(prompt_request(target, operation_id.clone()))
                    .await
            }
            RequestKind::Load => {
                self.supervisor
                    .load(ConversationLoadRequest {
                        operation_id: operation_id.clone(),
                        target: target.clone(),
                        generation: None,
                        requested_by: actor.clone(),
                        approver: actor,
                        working_directory: "/fixture".to_owned().try_into().unwrap(),
                        requested_policy: ProviderRequestedPolicy {
                            access: RouterAccess::WriteRestricted,
                        },
                    })
                    .await
            }
            RequestKind::Close => {
                self.supervisor
                    .close(ConversationCloseRequest {
                        operation_id: operation_id.clone(),
                        target: target.clone(),
                        generation: None,
                        requested_by: actor.clone(),
                        approver: actor,
                    })
                    .await
            }
            RequestKind::Reopen => {
                self.supervisor
                    .reopen(ConversationReopenRequest {
                        operation_id: operation_id.clone(),
                        target: target.clone(),
                        generation: None,
                        requested_by: actor.clone(),
                        approver: actor,
                    })
                    .await
            }
            RequestKind::SettingsSet => {
                let refusal = self
                    .supervisor
                    .settings_set(ProviderSettingsSetRequest {
                        target: target.clone(),
                        actor,
                        setting: ProviderSettingName::Mode,
                        value: "ask".to_owned(),
                        full_access_approval_id: None,
                    })
                    .await
                    .expect_err("cannot configure an unknown session");
                assert_eq!(refusal.kind, ProviderSettingsFailureKind::NotFound);
                assert_eq!(refusal.target.as_ref(), Some(target));
                return;
            }
        };
        let refusal = result.expect_err("unknown session must be refused before admission");
        assert_eq!(refusal.kind, ConversationOperationFailureKind::NotFound);
        assert_eq!(refusal.stage, ConversationOperationFailureStage::Admission);
        assert_eq!(refusal.effect, ProviderOperationEffect::None);
        assert_eq!(refusal.operation_id, Some(operation_id));
        assert_eq!(refusal.target.as_ref(), Some(target));
    }

    pub(super) async fn shutdown(self) {
        self.supervisor.shutdown().await.expect("drain supervisor");
        assert_eq!(self.messages.close().await, CloseReport::Closed);
    }
}

fn prompt_request(target: &SessionRef, operation_id: OperationId) -> ConversationPromptRequest {
    ConversationPromptRequest {
        operation_id,
        input_id: None,
        target: target.clone(),
        generation: None,
        requested_by: target.clone().into(),
        approver: target.clone().into(),
        prompt: MessageContent::HumanUser {
            text: "hello".to_owned().try_into().unwrap(),
        },
        delivery: MessageDelivery::Auto,
    }
}

// A missing endpoint would also return NotFound, but before session admission.
struct AdmissionConnection {
    shutdown_started: CancellationToken,
    shutdown_release: CancellationToken,
    shutdown_finished: CancellationToken,
}

impl HarnessConnection for AdmissionConnection {
    fn session_provider(&self, tasks: TaskTracker) -> Arc<SessionHarnessProvider> {
        harness_refusing_first_activation(tasks)
    }

    fn capabilities(&self, _: Option<CapabilityReport>) -> RequestFuture<'_, CapabilityReport> {
        Box::pin(async {
            CapabilityReport {
                load: true,
                close: true,
                ..Default::default()
            }
        })
    }

    fn prepare_prompt(
        &self,
        _: ProviderTurnInput,
        _: Option<CapabilityReport>,
    ) -> RequestFuture<'_, Result<PreparedPrompt, PromptRefusal>> {
        panic!("unknown session reached prompt preparation")
    }

    fn take_permission_refusal(
        &self,
        _: &OperationId,
    ) -> Option<ExternalProviderApprovalRefusalReason> {
        None
    }

    fn reuses_setting_confirmation(&self, _: ProviderSettingKind) -> bool {
        false
    }
    fn ended_on_oversized_message(&self) -> bool {
        false
    }
    fn shutdown(&self) -> RequestFuture<'_, ConnectionShutdown> {
        Box::pin(async {
            self.shutdown_started.cancel();
            self.shutdown_release.cancelled().await;
            self.shutdown_finished.cancel();
            ConnectionShutdown::Stopped
        })
    }
}

impl crate::external_provider_supervisor::harness_connection::HostConnection
    for AdmissionConnection
{
    fn attach_approval_custody(
        &self,
        _: crate::external_provider_supervisor::harness_connection::HostApprovalAttachment,
    ) {
    }
}
