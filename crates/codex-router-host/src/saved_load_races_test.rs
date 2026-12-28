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
use router_clock::{ManualClock, RuntimeClock};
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
        let root = tempfile::tempdir().unwrap();
        let clock = Arc::new(ManualClock::new("2026-12-27T12:00:00Z".parse().unwrap()));
        let identity = ExternalProviderSupervisor::schedule_fixture_binding();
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
                    antigravity_account_id: None,
                    target: target.clone(),
                    working_directory: root.path().display().to_string().try_into().unwrap(),
                    requested_policy: ProviderRequestedPolicy {
                        access: RouterAccess::WriteRestricted,
                    },
                    created_by: target.clone().into(),
                    approver: target.clone().into(),
                    updated_at_ms: 1,
                    resume: Default::default(),
                },
                &attachment,
                &ProviderRegistrationLaunch {
                    agent_program: StoredHarness::Cursor,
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
            .respond("init",json!({"protocolVersion":1,"agentCapabilities":{"loadSession":true,"mcpCapabilities":{"http":true},"sessionCapabilities":{"close":{}}}}))
            .expect_recorded_request("load","session/load",id.clone(),&wire);
        let script = if hold_load {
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
            Arc::new(acp_provider_adapters::StandardAcpBehavior),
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
            SavedChange::Pending | SavedChange::Archive => {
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
                if change == SavedChange::Archive {
                    let ending = ProviderSessionEnding::Settled {
                        central_session_id: central(),
                        settlement: StoredSessionSettlement::Ended {
                            cause: StoredEndCause::EndedForGood {},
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
}

#[derive(Default)]
struct WakeRetry(Notify);
impl crate::NoticeDeliveryPauses for WakeRetry {
    fn before_retain(&self, _: &ApprovalRequestId) -> BoxFuture<'static, ()> {
        Box::pin(std::future::ready(()))
    }
    fn before_drain_submits(&self, _: &[ApprovalRequestId]) -> BoxFuture<'static, ()> {
        Box::pin(std::future::ready(()))
    }
    fn before_drain_settles(
        &self,
        _: &[ApprovalRequestId],
        _: provider_session_machines::approval_notice_queue::DrainSettlement,
    ) -> BoxFuture<'static, ()> {
        Box::pin(std::future::ready(()))
    }
    fn wake_retry_scheduled(&self, session: &CentralSessionId) {
        assert_eq!(session, &central());
        self.0.notify_one();
    }
}

async fn wake_after_save(change: SavedChange) {
    let rig = LoadRig::start(false).await;
    let mut credentials = CredentialsStore::open_in_directory(rig.root.path())
        .await
        .unwrap();
    let write = SessionCredentialWrite::new(
        central(),
        MACHINE.parse().unwrap(),
        ORG.to_owned(),
        ENROLLMENT.to_owned(),
        WORKSPACE.parse().unwrap(),
        StoredCredentialHarness::Cursor,
        String::from(rig.target.endpoint.service_id.clone()),
        String::from(rig.target.endpoint.endpoint_id.clone()),
        SESSION.parse().unwrap(),
        vec![1, 2, 3, 4],
    )
    .unwrap();
    credentials
        .save_session_credential(&write, rig.clock.utc_now().timestamp_millis())
        .await
        .unwrap();
    let slot = Arc::new(OnceLock::from(Arc::new(Mutex::new(credentials))));
    let book = NoticeBook::default();
    let (give_up, mut given_up) = mpsc::unbounded_channel();
    let bridge = Arc::new(CompositeWakeBridge {
        supervisor: rig.supervisor.clone(),
        store: Arc::downgrade(&rig.store),
        ownership: rig.ownership.clone(),
        book: book.clone(),
        machine: Some(MACHINE.parse().unwrap()),
        lookup: credentials_lookup(slot.clone()),
        claude: MockTerminal::answering(Answer::NotHere, Arc::default(), 1),
        claude_check: Arc::new(|_, _| panic!("Cursor never checks a Claude terminal")),
        codex: codex_tier(Answer::NotHere, Arc::default(), 2),
        fallback: Some(Arc::new(Fallback(give_up))),
        clock: rig.clock.clone(),
    });
    let retry = Arc::new(WakeRetry::default());
    let port = rig
        .supervisor
        .approval_notice_delivery_port_with_wake_and_pauses(
            slot,
            book,
            Some(bridge.clone()),
            Some(retry.clone()),
        );
    let request: ApprovalRequestId = "019c0000-0000-7000-8000-00000000aa07".parse().unwrap();
    assert_eq!(
        port.wake_if_managed(central(), request.clone(), WakeStartMode::LoadNow)
            .await,
        Answer::Kept
    );
    rig.ownership.arrived.notified().await;
    rig.save(change).await;
    rig.ownership.release.notify_one();
    let closed = change != SavedChange::Pending;
    tokio::select! {
        ids = given_up.recv() => {
            assert!(closed, "pending settlement gave up the retained wake");
            assert_eq!(ids,Some(vec![request]));
        }
        () = retry.0.notified() => assert!(!closed, "a closed session scheduled a retry"),
    }
    assert!(matches!(
        (closed, bridge.check_saved_state(&rig.target).await),
        (true, WakeSavedStateCheck::ClosedOrArchived) | (false, WakeSavedStateCheck::Unreadable)
    ));
    rig.assert_no_load(closed).await;
}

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
            reason: StartFailureReason::SessionBusy
        }]
    );
    rig.assert_no_load(true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn saved_close_reaches_the_immediate_load_after_setup_before_the_agent_answers() {
    let rig = LoadRig::start(true).await;
    let runtime =
        crate::provider_test_support::fixture_runtime_for(&rig.supervisor, &rig.target.endpoint)
            .unwrap();
    let (setup_read, start_wire) = runtime.preparation_fixture.pause_before_restore_wire();
    let (_prepared, activate) = runtime.preparation_fixture.pause_restore();
    rig.ownership.release.notify_one();
    let load = ensure_provider_session_loaded(
        &rig.supervisor,
        &rig.store,
        rig.ownership.as_ref(),
        &rig.target,
        LoadPolicy::MayLoad,
    );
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
    assert!(matches!(
        load.await,
        ProviderSessionLoadOutcome::ClosedWhileLoading { .. }
    ));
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
}
