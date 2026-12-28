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
    let messages = if change == SavedChange::Revoked {
        rig.save(change).await;
        let mut store = rig.store.lock().await;
        assert_eq!(
            store
                .session_state_with_closures_by_id(&SESSION.parse().unwrap())
                .await
                .unwrap(),
            Some((SessionDesiredState::Open, 0))
        );
        assert!(matches!(
            store
                .provider_registration_state(&rig.target)
                .await
                .unwrap(),
            Some(switchboard_session_store_contracts::ProviderRegistrationState::Ended { .. })
        ));
        drop(store);
        let messages = offline_messages(&rig);
        install_registration(
            &rig.supervisor,
            rig.store.clone(),
            &messages,
            slot.get().unwrap().clone(),
            rig.root.path(),
        )
        .await;
        Some(messages)
    } else {
        None
    };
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
    let answer = port
        .wake_if_managed(central(), request.clone(), WakeStartMode::LoadNow)
        .await;
    if let Some(messages) = messages {
        assert_eq!(answer, Answer::NotHere);
        assert!(matches!(
            bridge.check_saved_state(&rig.target).await,
            WakeSavedStateCheck::ClosedOrArchived
        ));
        assert!(rig.supervisor.owner_session_snapshot(&rig.target).is_none());
        rig.supervisor.shutdown().await.unwrap();
        assert!(!rig.root.path().join("wire.jsonl").exists());
        assert_eq!(
            messages.close().await,
            switchboard_message_system::CloseReport::Closed
        );
        return;
    }
    assert_eq!(answer, Answer::Kept);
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

#[derive(Clone, Copy)]
enum ArchiveSource {
    Command,
    Central,
}

async fn end_at_central(
    supervisor: &ExternalProviderSupervisor,
    messages: &switchboard_message_system::MessageSystem,
    target: &SessionRef,
    clock: &ManualClock,
) {
    use central_link_protocol::session_lifecycle_rpc::EndFleetSessionRpc;
    use fleet_identity_protocol::{
        EndFleetSession, EndFleetSessionReply, EndSessionTarget, RouterEndCause,
    };
    use switchboard_message_system::CentralWorkOutcome;
    let calls = messages.central_calls();
    let link = calls.registered_link().unwrap();
    let session_id = supervisor
        .registration_slot()
        .get()
        .unwrap()
        .registered_central_session_id(target)
        .await
        .unwrap()
        .unwrap();
    let reply = calls
        .call_on::<EndFleetSessionRpc>(
            &link,
            link.enrollment().organization_id.clone(),
            EndFleetSession {
                target: EndSessionTarget::CentralId {
                    session_id,
                    attachment_generation: workspace_ids::AttachmentGeneration::INITIAL,
                },
                cause: RouterEndCause::EndedForGood {},
            },
            clock
                .monotonic_now()
                .after(std::time::Duration::from_secs(10)),
        )
        .await;
    assert!(matches!(
        reply,
        CentralWorkOutcome::Answered(EndFleetSessionReply::Settled { .. })
    ));
    supervisor
        .start_central_registration_reconciliation(messages.status())
        .await;
}

async fn archive_during_load(source: ArchiveSource) {
    use collaboration_protocol::ProviderIdentity;
    use session_event_model::{SessionEvent, SessionState};
    use switchboard_message_system::test_support::EPOCH;
    use switchboard_session_command_service::{
        ArchiveOutcome, CentralSessionCommandPort, turn_end_channel,
    };

    let clock = Arc::new(ManualClock::new(EPOCH.parse().unwrap()));
    let (central, _enrolled, mac) = crate::provider_test_support::enroll_session_mac(&clock).await;
    let root = collaboration_central_tokio::test_support::socket_root().unwrap();
    let store = Arc::new(Mutex::new(
        ProviderOperationStore::open(&root.path().join("provider.sqlite"))
            .await
            .unwrap(),
    ));
    let identity = ExternalProviderSupervisor::schedule_fixture_binding();
    let target = SessionRef {
        endpoint: identity.endpoint.clone(),
        session_id: SESSION.to_owned().try_into().unwrap(),
    };
    let socket = root.path().join("load.sock");
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    let script = AcpFixtureScript::new()
        .expect_request("init","initialize",json!({"protocolVersion":1}))
        .respond("init",json!({"protocolVersion":1,"agentCapabilities":{"loadSession":true,"mcpCapabilities":{"http":true}}}))
        .expect_request("load","session/load",json!({"sessionId":SESSION}))
        .wait_for_socket_signal(&socket)
        .respond("load",json!({}))
        .wait_for_socket_signal(&socket);
    let (supervisor, hub) = bind_scripted_provider(
        identity,
        script.launch(),
        store.clone(),
        Arc::new(acp_provider_adapters::StandardAcpBehavior),
        clock.clone(),
    )
    .await
    .unwrap();
    let supervisor = Arc::new(supervisor);
    let credentials = CredentialsStore::open_in_directory_with_clock(root.path(), clock.as_ref())
        .await
        .unwrap();
    install_registration(
        &supervisor,
        store.clone(),
        &mac.system,
        Arc::new(Mutex::new(credentials)),
        root.path(),
    )
    .await;
    let operator =
        crate::provider_test_support::register_sleeping_session(&supervisor, &target, root.path())
            .await;
    let session = ProviderIdentity::session_to_board(&target).unwrap();
    let ownership = Arc::new(OwnershipGate::default());
    ownership.release.notify_one();
    let load = ensure_provider_session_loaded(
        &supervisor,
        &store,
        ownership.as_ref(),
        &target,
        LoadPolicy::MayLoad,
    );
    tokio::pin!(load);
    let (release, _) = tokio::select! {
        reached = listener.accept() => reached.unwrap(),
        result = &mut load => panic!("load stopped before wire: {result:?}"),
    };
    let owner = supervisor.session_owner_for(&target).unwrap();
    let snapshots = owner.snapshots();
    let SessionLifecycle::Loading { generation, .. } = snapshots.borrow().lifecycle else {
        panic!("missing loading run")
    };
    let mut reader = hub.attach_or_prepare_live(session.clone()).await.unwrap();
    match source {
        ArchiveSource::Command => {
            let shared = Arc::new(SharedSessionStore::new(store.clone()));
            let adapter = crate::session_command_adapter::HostSessionCommandAdapter {
                owner_person: None,
                supervisor: supervisor.clone(),
                hub: Arc::new(collaboration_service::JoinedSessionEventHub::new(
                    hub.clone(),
                    shared.clone(),
                )),
                restore_store: store.clone(),
                store: shared,
                ownership: ownership.clone(),
                local_owner: operator,
                turn_ends: turn_end_channel().0,
            };
            let key = switchboard_session_log::SessionLogKey::for_hub_session(
                &String::from(target.endpoint.service_id.clone()),
                &String::from(target.endpoint.endpoint_id.clone()),
                SESSION,
            );
            assert!(matches!(
                adapter
                    .end_session(&key, workspace_ids::AttachmentGeneration::INITIAL)
                    .await
                    .unwrap(),
                ArchiveOutcome::Archived
            ));
        }
        ArchiveSource::Central => end_at_central(&supervisor, &mac.system, &target, &clock).await,
    }
    // Both an owner rebase and an archive replace the hub's broadcast channel.
    loop {
        match reader.receiver.recv().await.unwrap().event {
            SessionEvent::ResyncRequired { .. } => {
                reader = hub.attach_loaded_live(&session).await.unwrap();
                if hub.live_state(&session).await == Some(SessionState::Archived) {
                    break;
                }
            }
            SessionEvent::StateChanged {
                state: SessionState::Archived,
            } => break,
            SessionEvent::StateChanged { state } => assert_eq!(state, SessionState::Unloaded),
            _ => {}
        }
    }
    let mut archived = hub.attach_loaded_live(&session).await.unwrap();
    assert_eq!(hub.live_state(&session).await, Some(SessionState::Archived));
    owner.drain_events_for_test().await;
    let retired = SessionLifecycle::NotLoaded { last: generation };
    assert_eq!(snapshots.borrow().lifecycle, retired);
    assert!(matches!(
        load.await,
        ProviderSessionLoadOutcome::ClosedWhileLoading {
            phase: RestorePhase::Attempted
        }
    ));
    assert!(matches!(
        store
            .lock()
            .await
            .session_state_for_target(&target)
            .await
            .unwrap(),
        Some((SessionDesiredState::Archived, _))
    ));
    drop(release);
    // The second connection is only made after the agent wrote the late reply.
    let (answered, _) = listener.accept().await.unwrap();
    owner.drain_events_for_test().await;
    assert_eq!(snapshots.borrow().lifecycle, retired);
    assert_eq!(hub.live_state(&session).await, Some(SessionState::Archived));
    assert!(matches!(
        archived.receiver.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));
    drop(answered);
    supervisor.shutdown().await.unwrap();
    assert_eq!(
        mac.system.close().await,
        switchboard_message_system::CloseReport::Closed
    );
    central.close().await.unwrap();
}

#[tokio::test]
async fn archive_command_retires_loading_before_the_late_agent_reply() {
    Box::pin(archive_during_load(ArchiveSource::Command)).await;
}

#[tokio::test]
async fn central_archive_catch_up_retires_loading_before_the_late_agent_reply() {
    Box::pin(archive_during_load(ArchiveSource::Central)).await;
}
