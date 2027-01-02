//! The first saved-state check has passed when ownership is asked.
//! Change the actual store there, then let the normal owner and lane run.
use super::super::{WakeStartMode, credentials_lookup, wake_bridge::CompositeWakeBridge};
use super::{Answer, MockTerminal, codex_tier};
use crate::{
    ExternalProviderSupervisor, LiveSessionOwnership, LiveSessionOwnershipCheck,
    approval_notice_book::NoticeBook,
    external_provider_supervisor::{ApprovalNoticeWakePort, WakeSavedStateCheck},
    provider_acp_session_loading::{ProviderSessionLoadOutcome, ensure_provider_session_loaded},
    provider_schedule_delivery::managed_schedule_runner,
    provider_test_support::{AcpFixtureScript, bind_scripted_provider},
};
use collaboration_contracts::{DeliveryFuture, LoadPolicy, SessionEventHub};
use collaboration_protocol::{
    ConversationCloseRequest, ConversationOperationSettlement, ConversationOperationWaitOutput,
    ConversationOperationWaitRequest, OperationId, PositiveSeconds, ProviderRequestedPolicy,
    RouterAccess, SessionRef,
};
use collaboration_runtime::scheduled_prompt_runner::ScheduledPromptOutcomes;
use futures_util::future::BoxFuture;
use provider_session_machines::{
    session_lifecycle_machine::SessionLifecycle,
    session_owner::{RestoreDisposition, RestoreFailure, RestorePhase},
};
use router_clock::{ClockNow, ManualClock};
use serde_json::json;
use std::sync::{Arc, OnceLock};
use switchboard_coordination_ports::schedule_tools::{ScheduleRunOutcome, StartFailureReason};
use switchboard_credentials_store::{
    CredentialsStore, SessionCredentialWrite, StoredCredentialHarness,
};
use switchboard_message_custody::fallback_nudge::{
    FallbackNudgePort, WaitingFallbackBatch, WaitingFallbackPayload,
};
use switchboard_message_system::approval_notice_driver::{ApprovalRequestId, CentralSessionId};
use switchboard_session_store::{ProviderOperationStore, SharedSessionStore};
use switchboard_session_store_contracts::{
    ProviderRegistrationAttachment, ProviderRegistrationCreator, ProviderRegistrationLaunch,
    ProviderSessionBinding, ProviderSessionEnding, ProviderSessionRecord, SessionDesiredState,
    StoredEndCause, StoredHarness, StoredSessionKind, StoredSessionSettlement,
};
use tokio::sync::{Mutex, Notify, mpsc};

const MACHINE: &str = "019c0000-0000-7000-8000-00000000aa02";
const ORG: &str = "019c0000-0000-7000-8000-00000000aa03";
const ENROLLMENT: &str = "019c0000-0000-7000-8000-00000000aa04";
const WORKSPACE: &str = "019c0000-0000-7000-8000-00000000aa05";
const SESSION: &str = "sleeping-parent";
fn central() -> CentralSessionId {
    "019c0000-0000-7000-8000-00000000aa06".parse().unwrap()
}

#[derive(Default)]
struct OwnershipGate {
    arrived: Notify,
    release: Notify,
}
impl LiveSessionOwnershipCheck for OwnershipGate {
    fn check<'a>(&'a self, _: &'a SessionRef) -> DeliveryFuture<'a, LiveSessionOwnership> {
        Box::pin(async move {
            self.arrived.notify_one();
            self.release.notified().await;
            Ok(LiveSessionOwnership::NotLive)
        })
    }
}

struct Fallback(mpsc::UnboundedSender<Vec<ApprovalRequestId>>);
impl FallbackNudgePort for Fallback {
    fn enqueue_waiting(&self, batch: WaitingFallbackBatch) {
        let WaitingFallbackPayload::ApprovalNotice { approval_ids } = batch.payload else {
            panic!("unexpected fallback")
        };
        self.0.send(approval_ids).unwrap();
    }
    fn notify_inbox_read(&self, _: &workspace_ids::SessionRef, _: &[workspace_ids::MessageId]) {}
    fn notify_approvals_observed(&self, _: &workspace_ids::SessionRef, _: &[ApprovalRequestId]) {}
}

struct LoadRig {
    root: tempfile::TempDir,
    target: SessionRef,
    clock: Arc<ManualClock>,
    store: Arc<Mutex<ProviderOperationStore>>,
    supervisor: Arc<ExternalProviderSupervisor>,
    hub: Arc<dyn SessionEventHub>,
    ownership: Arc<OwnershipGate>,
    attachment: ProviderRegistrationAttachment,
}

impl LoadRig {
    async fn start(hold_load: bool) -> Self {
        Self::with_recovery(hold_load, false).await
    }
    async fn with_recovery(hold_load: bool, human: bool) -> Self {
        Self::with_agent(
            hold_load,
            human,
            collaboration_protocol::ProviderKind::Cursor,
            None,
        )
        .await
    }
    async fn with_agent(
        hold_load: bool,
        human: bool,
        program: collaboration_protocol::ProviderKind,
        load_error: Option<i32>,
    ) -> Self {
        use collaboration_protocol::ProviderKind;
        let root = tempfile::tempdir().unwrap();
        let clock = Arc::new(ManualClock::new("2026-12-27T12:00:00Z".parse().unwrap()));
        let mut identity = ExternalProviderSupervisor::schedule_fixture_binding();
        identity.endpoint.endpoint_id = program
            .canonical_endpoint_id()
            .to_owned()
            .try_into()
            .unwrap();
        identity.runtime.provider = program;
        let harness = match program {
            ProviderKind::Codex => StoredHarness::Codex,
            ProviderKind::Antigravity => StoredHarness::Antigravity,
            ProviderKind::ClaudeCode => StoredHarness::Claude,
            ProviderKind::Cursor => StoredHarness::Cursor,
        };
        let target = SessionRef {
            endpoint: identity.endpoint.clone(),
            session_id: SESSION.to_owned().try_into().unwrap(),
        };
        let attachment = ProviderRegistrationAttachment {
            machine_id: MACHINE.parse().unwrap(),
            organization_id: ORG.parse().unwrap(),
            enrollment_id: ENROLLMENT.to_owned().try_into().unwrap(),
            workspace_id: WORKSPACE.parse().unwrap(),
        };
        let mut store = ProviderOperationStore::open(&root.path().join("provider.sqlite"))
            .await
            .unwrap();
        store
            .record_provider_launch(
                &ProviderSessionRecord {
                    desired_state: SessionDesiredState::Open,
                    antigravity_account_id: (program == ProviderKind::Antigravity)
                        .then(|| "019c0000-0000-7000-8000-00000000aa09".parse().unwrap()),
                    target: target.clone(),
                    working_directory: root.path().display().to_string().try_into().unwrap(),
                    requested_policy: ProviderRequestedPolicy {
                        access: RouterAccess::WriteRestricted,
                    },
                    created_by: if human {
                        collaboration_protocol::ProviderIdentity::try_human(
                            "test-operator".to_owned(),
                        )
                        .unwrap()
                    } else {
                        target.clone().into()
                    },
                    approver: target.clone().into(),
                    updated_at_ms: 1,
                    resume: Default::default(),
                },
                &attachment,
                &ProviderRegistrationLaunch {
                    central_grant_origin: false,
                    agent_program: harness,
                    creator: ProviderRegistrationCreator::RouterOperator,
                    session_kind: StoredSessionKind::Ordinary {},
                },
            )
            .await
            .unwrap();
        store
            .save_provider_registration(
                &target,
                &attachment,
                &ProviderSessionBinding::new(central()),
                2,
            )
            .await
            .unwrap();
        let store = Arc::new(Mutex::new(store));
        let wire = root.path().join("wire.jsonl");
        let id = json!({"sessionId":SESSION});
        let script = AcpFixtureScript::new()
            .expect_request("init","initialize",json!({"protocolVersion":1}))
            .respond("init",json!({"protocolVersion":1,"agentCapabilities":{"loadSession":load_error!=Some(-32601),"mcpCapabilities":{"http":true},"sessionCapabilities":{"close":{}}}}))
            .expect_recorded_request("load","session/load",id.clone(),&wire);
        let script = if let Some(code) = load_error {
            script.respond_error("load", code)
        } else if human {
            script
                .respond("load", json!({}))
                .expect_recorded_request("prompt", "session/prompt", id, &wire)
                .respond("prompt", json!({"stopReason":"end_turn"}))
        } else if hold_load {
            script
                .respond("load", json!({}))
                .expect_recorded_request("close", "session/close", id, &wire)
                .respond("close", json!({}))
        } else {
            script.respond("load", json!({}))
        };
        let (supervisor, hub) = bind_scripted_provider(
            identity,
            script.launch(),
            store.clone(),
            if program == ProviderKind::Antigravity {
                Arc::new(acp_provider_adapters::AntigravityAcpBehavior)
            } else {
                Arc::new(acp_provider_adapters::StandardAcpBehavior)
            },
            clock.clone(),
        )
        .await
        .unwrap();
        let hub = Arc::new(collaboration_service::JoinedSessionEventHub::new(
            hub,
            Arc::new(SharedSessionStore::new(store.clone())),
        ));
        Self {
            root,
            clock,
            target,
            store,
            attachment,
            supervisor: Arc::new(supervisor),
            hub,
            ownership: Arc::default(),
        }
    }

    async fn save(&self, change: SavedChange) {
        let mut store = self.store.lock().await;
        match change {
            SavedChange::Close => assert!(
                store
                    .set_session_desired_state(
                        &self.target,
                        SessionDesiredState::Closed { closed_at_ms: 3 },
                        3
                    )
                    .await
                    .unwrap()
            ),
            SavedChange::Pending | SavedChange::Archive | SavedChange::Revoked => {
                store
                    .save_attachment_generation(
                        &self.target,
                        &self.attachment,
                        &central(),
                        workspace_ids::AttachmentGeneration::INITIAL,
                        3,
                    )
                    .await
                    .unwrap();
                if change != SavedChange::Pending {
                    let ending = ProviderSessionEnding::Settled {
                        central_session_id: central(),
                        settlement: StoredSessionSettlement::Ended {
                            cause: if change == SavedChange::Archive {
                                StoredEndCause::EndedForGood {}
                            } else {
                                StoredEndCause::Revoked {}
                            },
                            time: "2026-12-27T12:00:00.000Z".to_owned().try_into().unwrap(),
                        },
                    };
                    assert!(
                        store
                            .settle_provider_registration(
                                &self.target,
                                &self.attachment,
                                &ending,
                                4
                            )
                            .await
                            .unwrap()
                    );
                }
            }
        }
    }

    async fn assert_no_load(&self, closed: bool) {
        let snapshot = self
            .supervisor
            .owner_session_snapshot(&self.target)
            .expect("setup reached the owner");
        assert!(matches!(
            snapshot.lifecycle,
            SessionLifecycle::NotLoaded { .. }
        ));
        let result = snapshot.last_restore.expect("retired restore");
        assert_eq!(result.phase, RestorePhase::Preflight);
        assert!(
            matches!(
                result.disposition,
                RestoreDisposition::Retired {
                    failure: RestoreFailure::Closed,
                    ..
                }
            ) == closed
        );
        self.supervisor.shutdown().await.unwrap();
        assert!(
            !self.root.path().join("wire.jsonl").exists(),
            "the agent received session/load"
        );
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SavedChange {
    Close,
    Archive,
    Pending,
    Revoked,
}

#[path = "restart_resume_adapter_test.rs"]
mod restart_resume_adapter_test;
#[path = "saved_wake_race.rs"]
mod saved_wake_race;
use saved_wake_race::wake_after_save;

#[tokio::test]
async fn wake_after_saved_close_ends_before_load() {
    Box::pin(wake_after_save(SavedChange::Close)).await;
}
#[tokio::test]
async fn wake_after_saved_archive_ends_before_load() {
    Box::pin(wake_after_save(SavedChange::Archive)).await;
}
#[tokio::test]
async fn wake_during_pending_settlement_waits_without_load() {
    Box::pin(wake_after_save(SavedChange::Pending)).await;
}

#[derive(Default)]
struct ScheduleAnswers(std::sync::Mutex<Vec<ScheduleRunOutcome>>);
impl ScheduledPromptOutcomes for ScheduleAnswers {
    fn mark_submission_started(&self) {
        panic!("schedule reached the agent");
    }
    fn report(&self, outcome: ScheduleRunOutcome) -> futures_util::future::BoxFuture<'_, ()> {
        self.0.lock().unwrap().push(outcome);
        Box::pin(std::future::ready(()))
    }
}

#[tokio::test]
async fn schedule_closed_during_ownership_check_does_not_load() {
    let rig = LoadRig::start(false).await;
    let runner = managed_schedule_runner(
        rig.supervisor.clone(),
        rig.ownership.clone(),
        rig.hub.clone(),
        rig.store.clone(),
    );
    let answers = ScheduleAnswers::default();
    let run = runner.execute(SESSION, "must not run", &answers);
    tokio::pin!(run);
    tokio::select! {
        () = rig.ownership.arrived.notified() => {},
        () = &mut run => panic!("schedule stopped before ownership"),
    }
    rig.save(SavedChange::Close).await;
    rig.ownership.release.notify_one();
    run.await;
    assert_eq!(
        *answers.0.lock().unwrap(),
        [ScheduleRunOutcome::StartFailed {
            reason: StartFailureReason::SessionBlocked
        }]
    );
    rig.assert_no_load(true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn saved_close_reaches_the_immediate_load_after_setup_before_the_agent_answers() {
    let rig = LoadRig::start(true).await;
    let load = ensure_provider_session_loaded(
        &rig.supervisor,
        &rig.store,
        rig.ownership.as_ref(),
        &rig.target,
        LoadPolicy::MayLoad,
    );
    let outcome = close_after_setup(&rig, load).await;
    assert!(matches!(
        outcome,
        ProviderSessionLoadOutcome::ClosedWhileLoading { .. }
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn schedule_closed_after_setup_is_blocked_instead_of_retried() {
    let rig = LoadRig::start(true).await;
    let runner = managed_schedule_runner(
        rig.supervisor.clone(),
        rig.ownership.clone(),
        rig.hub.clone(),
        rig.store.clone(),
    );
    let answers = ScheduleAnswers::default();
    close_after_setup(&rig, runner.execute(SESSION, "must not run", &answers)).await;
    assert_eq!(
        *answers.0.lock().unwrap(),
        [ScheduleRunOutcome::StartFailed {
            reason: StartFailureReason::SessionBlocked
        }]
    );
}

async fn close_after_setup<T: std::fmt::Debug>(rig: &LoadRig, load: impl Future<Output = T>) -> T {
    let runtime =
        crate::provider_test_support::fixture_runtime_for(&rig.supervisor, &rig.target.endpoint)
            .unwrap();
    let (setup_read, start_wire) = runtime.preparation_fixture.pause_before_restore_wire();
    let (_prepared, activate) = runtime.preparation_fixture.pause_restore();
    rig.ownership.release.notify_one();
    tokio::pin!(load);
    tokio::select! {
        arrived = setup_read => arrived.unwrap(),
        result = &mut load => panic!("load did not reach the agent: {result:?}"),
    };
    let owner = rig.supervisor.session_owner_for(&rig.target).unwrap();
    let mut snapshots = owner.snapshots();
    let SessionLifecycle::Loading { generation, .. } = snapshots.borrow().lifecycle else {
        panic!("load was not visible at the agent")
    };
    let operation_id = OperationId::generate();
    let store = rig.store.clone();
    let (saved, committed) = tokio::sync::oneshot::channel();
    rig.supervisor
        .close_with_authority(
            ConversationCloseRequest {
                operation_id: operation_id.clone(),
                target: rig.target.clone(),
                generation: None,
                requested_by: rig.target.clone().into(),
                approver: rig.target.clone().into(),
            },
            move |target, _| async move {
                assert!(
                    store
                        .lock()
                        .await
                        .set_session_desired_state(
                            &target,
                            SessionDesiredState::Closed { closed_at_ms: 3 },
                            3
                        )
                        .await
                        .unwrap()
                );
                saved.send(()).unwrap();
                Ok(())
            },
        )
        .await
        .unwrap();
    committed.await.unwrap();
    start_wire.send(()).unwrap();
    snapshots.wait_for(|snapshot| matches!(snapshot.lifecycle,
        SessionLifecycle::Closing { generation: closing, .. } | SessionLifecycle::NotLoaded {last:closing} if closing == generation)).await.unwrap();
    drop(activate);
    let closed = rig
        .supervisor
        .wait(ConversationOperationWaitRequest {
            operation_id,
            timeout_seconds: PositiveSeconds::try_from(30).unwrap(),
        })
        .await
        .unwrap();
    assert!(
        matches!(
            closed.output,
            ConversationOperationWaitOutput::Available {
                settlement: ConversationOperationSettlement::Closed {
                    router_closed: false,
                    ..
                }
            }
        ),
        "{closed:?}"
    );
    let outcome = load.await;
    assert!(matches!(
        snapshots.borrow().lifecycle,
        SessionLifecycle::NotLoaded { .. }
    ));
    assert!(matches!(
        rig.store
            .lock()
            .await
            .session_state_for_target(&rig.target)
            .await
            .unwrap(),
        Some((SessionDesiredState::Closed { .. }, 1))
    ));
    let wire = std::fs::read_to_string(rig.root.path().join("wire.jsonl")).unwrap();
    let methods: Vec<_> = wire
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap()["method"].clone())
        .collect();
    assert_eq!(methods, [json!("session/load"), json!("session/close")]);
    rig.supervisor.shutdown().await.unwrap();
    outcome
}

fn offline_messages(rig: &LoadRig) -> switchboard_message_system::MessageSystem {
    use switchboard_message_system::{
        MessageRoots, MessageSystem,
        test_support::{KnownRecipient, RecordCustody, events_without_reads},
    };
    let (events, _received) = mpsc::unbounded_channel();
    MessageSystem::start(
        MessageRoots::new(
            rig.root.path().join("machine"),
            rig.root.path().join("secrets"),
        ),
        rig.clock.clone(),
        Arc::new(KnownRecipient("fixture-caller".parse().unwrap())),
        events_without_reads(Arc::new(RecordCustody(events))),
    )
}

async fn install_registration(
    supervisor: &ExternalProviderSupervisor,
    store: Arc<Mutex<ProviderOperationStore>>,
    messages: &switchboard_message_system::MessageSystem,
    credentials: Arc<Mutex<CredentialsStore>>,
    root: &std::path::Path,
) {
    use codex_router_secret_store::{
        data_key_custody::{DataKeyCreation, DataKeyCustody, KeychainDataKeyCustody},
        test_support::DeterministicTestKeychainAccess,
    };
    let custody = KeychainDataKeyCustody::with_keychain(
        root.join("secrets"),
        Arc::new(DeterministicTestKeychainAccess),
    );
    // Registration only opens existing custody. Give the isolated test store its ID first.
    custody.load(DataKeyCreation::MayCreate).await.unwrap();
    supervisor.require_central_start_authority(
        store,
        messages.central_calls(),
        custody,
        credentials,
        root,
    );
}

#[tokio::test]
async fn wake_for_ended_registration_with_open_desired_state_stops_before_ownership() {
    Box::pin(wake_after_save(SavedChange::Revoked)).await;
}

#[path = "saved_archive_race.rs"]
mod saved_archive_race;
use saved_archive_race::{ArchiveSource, archive_during_load};

#[tokio::test]
async fn archive_command_retires_loading_before_the_late_agent_reply() {
    Box::pin(archive_during_load(ArchiveSource::Command)).await;
}

#[tokio::test]
async fn central_archive_catch_up_retires_loading_before_the_late_agent_reply() {
    Box::pin(archive_during_load(ArchiveSource::Central)).await;
}

#[path = "sleeping_delivery_test.rs"]
mod sleeping_delivery;
