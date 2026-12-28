//! Joined command cases over the enrolled Mac, real local Central and scripted ACP peer.
use super::{
    Action, CommandResponse, DriverScenario, Ending, ManualClock, PromptPart, PromptSettings,
    ReadSessionDirectory, Reason, Scenario, SessionCommandPort, SessionLogWriter,
    daily_driver_fixture as fixture,
    faults::{Case, await_reconnect, central_rows},
    run,
};
use crate::external_provider_runtime::acp_scripted_fixture::AcpFixtureScript;
use serde_json::json;
use std::{
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use switchboard_session_command_service::{
    CommandAgentPort, CommandSender, CommandStep, CommandStepProbe, CompactOutcome,
};
use switchboard_session_log::{SessionLogFaultPoint, SessionLogStore, WaitingState};
use tokio::{net::UnixListener, sync::Notify};

#[tokio::test]
async fn closed_parent_forks_with_the_connections_capabilities() {
    Box::pin(run(Scenario::ForkAfterClose)).await
}
#[tokio::test]
async fn archived_parent_forks_without_changing_the_original() {
    Box::pin(run(Scenario::ForkAfterArchive)).await
}
#[tokio::test]
async fn dead_connection_before_a_fork_reports_unavailable() {
    Box::pin(run(Scenario::ForkAfterDisconnect)).await
}
#[tokio::test]
async fn a_drain_that_retires_the_turn_keeps_the_queue_paused() {
    Box::pin(run(Scenario::CloseDrain)).await
}
#[tokio::test]
async fn a_busy_owner_refuses_compact_as_running() {
    Box::pin(run(Scenario::CompactRefusal)).await
}
#[tokio::test]
async fn a_busy_owner_refuses_a_fresh_compaction_without_sending_it() {
    Box::pin(run(Scenario::FreshCompactWhileBusy)).await
}
#[tokio::test]
async fn child_binding_retries_beyond_the_caller_deadline() {
    Box::pin(run(Scenario::ChildBindingDeadline)).await
}
#[tokio::test]
async fn rejected_final_save_retries_without_repeating_the_fork() {
    Box::pin(run(Scenario::FinalSaveFailed)).await
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deadline_during_a_queued_save_keeps_the_confirmed_child() {
    Box::pin(run(Scenario::FinalSaveDeadline)).await
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn caller_dropped_during_a_queued_save_keeps_the_confirmed_child() {
    Box::pin(run(Scenario::FinalSaveDropped)).await
}
#[tokio::test]
async fn archive_cannot_replace_a_central_revocation() {
    Box::pin(run(Scenario::RevokedArchive)).await
}
#[tokio::test]
async fn lost_link_while_central_holds_register_leaves_no_child() {
    Box::pin(run(Scenario::LostRegister)).await
}
#[tokio::test]
async fn native_fork_never_claims_the_request() {
    Box::pin(run(Scenario::NativeFork)).await
}

#[derive(Default)]
pub(super) struct ForkSteps {
    pub(super) answered: Notify,
    binding: AtomicBool,
    saving: Notify,
    release: Mutex<Option<std::sync::mpsc::Sender<()>>>,
}
impl CommandStepProbe for ForkSteps {
    fn reached(&self, step: CommandStep) {
        match step {
            CommandStep::ForkAnswered => self.answered.notify_one(),
            CommandStep::ForkRegistered => self.binding.store(true, Ordering::SeqCst),
            _ => {}
        }
    }
}
impl ForkSteps {
    pub(super) async fn writer(
        self: &Arc<Self>,
        root: &Path,
        clock: Arc<ManualClock>,
        scenario: DriverScenario,
    ) -> Arc<SessionLogWriter> {
        let path = root.join("history.sqlite");
        if !matches!(
            scenario,
            DriverScenario::Case(Scenario::FinalSaveDeadline | Scenario::FinalSaveDropped)
        ) {
            return SessionLogWriter::open_running_for_test(&path, clock)
                .await
                .unwrap();
        }
        let state = self.clone();
        let store = SessionLogStore::open(&path)
            .await
            .unwrap()
            .with_probe(Box::new(move |point| {
                if point == SessionLogFaultPoint::BeforeCommit
                    && state.binding.swap(false, Ordering::SeqCst)
                {
                    let (release, wait) = std::sync::mpsc::channel();
                    *state.release.lock().unwrap() = Some(release);
                    state.saving.notify_one();
                    wait.recv().unwrap();
                }
            }));
        let (writer, task) = SessionLogWriter::with_store(store, clock, Default::default());
        writer.run_startup_recovery().await.unwrap();
        tokio::spawn(task.run(tokio_util::sync::CancellationToken::new()));
        writer
    }
}

pub(super) fn script(setup: AcpFixtureScript, scenario: Scenario, path: &Path) -> AcpFixtureScript {
    let socket = path.with_extension("sock");
    let parent = json!({"sessionId":"main-session"});
    let closing = |s: AcpFixtureScript| {
        s.expect_request("close", "session/close", parent.clone())
            .respond("close", json!({}))
    };
    let fork = |s: AcpFixtureScript| {
        s.expect_recorded_request("fork", "session/fork", parent.clone(), path)
            .respond("fork", json!({"sessionId":"child-session"}))
    };
    match scenario {
        Scenario::ForkAfterClose | Scenario::ForkAfterArchive => fork(closing(setup)),
        Scenario::FinalSaveDeadline | Scenario::FinalSaveDropped => fork(setup),
        Scenario::RevokedArchive => setup,
        Scenario::CloseDrain | Scenario::CompactRefusal | Scenario::FreshCompactWhileBusy => setup
            .expect_recorded_request("running", "session/prompt", parent.clone(), path)
            .wait_for_socket_signal(&socket)
            .expect_message(json!({"method":"session/cancel","params":parent}))
            .exit(),
        Scenario::ForkAfterDisconnect => setup
            .expect_recorded_request("running", "session/prompt", parent.clone(), path)
            .wait_for_socket_signal(&socket)
            .exit(),
        Scenario::NativeFork => setup,
        _ => panic!("wrong scenario"),
    }
}
fn fork() -> Action {
    Action::ForkSession { cut_item_id: None }
}
fn prompt() -> Action {
    Action::AutoPrompt {
        parts: vec![PromptPart::Text {
            text: "running".into(),
        }],
        settings: PromptSettings::unchanged(),
    }
}

impl Case<'_> {
    pub(super) async fn check_settlement(&mut self, scenario: Scenario) {
        match scenario {
            Scenario::ForkAfterArchive => self.fork_archived().await,
            Scenario::ForkAfterClose => {
                assert!(matches!(
                    self.send(Action::CloseSession).await,
                    Ending::Closed { .. }
                ));
                let answer = self.send(fork()).await;
                assert!(matches!(answer, Ending::Forked { .. }), "{answer:?}");
            }
            Scenario::FinalSaveDeadline | Scenario::FinalSaveDropped => {
                Box::pin(self.queued_save(scenario)).await
            }
            Scenario::LostRegister => self.lost_register().await,
            Scenario::CloseDrain
            | Scenario::CompactRefusal
            | Scenario::FreshCompactWhileBusy
            | Scenario::ForkAfterDisconnect => self.running_case(scenario).await,
            Scenario::RevokedArchive => self.revoked().await,
            Scenario::NativeFork => self.native().await,
            _ => panic!("wrong scenario"),
        }
    }

    async fn fork_archived(&self) {
        use switchboard_session_store_contracts::SessionDesiredState;
        assert!(matches!(
            self.send(Action::CloseSession).await,
            Ending::Closed { .. }
        ));
        let archive = self.send(Action::ArchiveSession).await;
        assert!(matches!(archive, Ending::Archived { .. }), "{archive:?}");
        let request = (self.command)(fork());
        let id = &request.address.session_id;
        let original = || async {
            let mut store = self.store.lock().await;
            (
                store.session_record(self.parent).await.unwrap().unwrap(),
                store
                    .provider_registration_state(self.parent)
                    .await
                    .unwrap()
                    .unwrap(),
                store
                    .archived_session(id)
                    .await
                    .unwrap()
                    .map(|row| (row.target, row.attachment, row.generation))
                    .unwrap(),
                store
                    .session_state_with_closures_by_id(id)
                    .await
                    .unwrap()
                    .unwrap(),
            )
        };
        let head = self.writer.head(self.key).await.unwrap().unwrap();
        let mut expected = self
            .writer
            .events_after(&head.history_id, 0, 256)
            .await
            .unwrap();
        assert_eq!(
            u64::try_from(expected.len()).unwrap(),
            head.newest_event_number
        );
        let before = original().await;
        assert_eq!(before.0.desired_state, SessionDesiredState::Archived);
        let central = central_rows(self.central, "main-session").await;
        assert_eq!(central.len(), 1);
        let waiting = self.writer.waiting_prompts(self.key).await.unwrap().entries;
        let answer = self
            .service
            .submit_command(self.driver, request.clone())
            .await;
        assert!(
            matches!(&answer, CommandResponse::Answered { ending: Ending::Forked {child, ..}, .. } if child.session_id != *id),
            "{answer:?}"
        );
        assert_eq!(
            self.service
                .submit_command(self.driver, request.clone())
                .await,
            answer
        );
        assert_eq!(original().await, before);
        let after = self.writer.head(self.key).await.unwrap().unwrap();
        assert_eq!(after.history_id, head.history_id);
        assert_eq!(after.last_item_place, head.last_item_place);
        assert_eq!(after.central_session_id, head.central_session_id);
        assert_eq!(after.workspace_id, head.workspace_id);
        let fork_events = self
            .writer
            .request_events(self.key, request.request_id.as_str())
            .await
            .unwrap();
        assert!(fork_events.iter().any(|event| matches!(
            event.record.payload,
            switchboard_session_log::SessionLogEventPayload::Forked { .. }
        )));
        expected.extend(fork_events);
        assert_eq!(
            u64::try_from(expected.len()).unwrap(),
            after.newest_event_number
        );
        assert_eq!(
            self.writer
                .events_after(&head.history_id, 0, 256)
                .await
                .unwrap(),
            expected
        );
        assert_eq!(
            self.writer.waiting_prompts(self.key).await.unwrap().entries,
            waiting
        );
        assert_eq!(central_rows(self.central, "main-session").await, central);
        assert_eq!(central_rows(self.central, "child-session").await.len(), 1);
        assert_eq!(
            fixture::frames(self.path)
                .iter()
                .filter(|f| f["method"] == "session/fork")
                .count(),
            1
        );
    }

    async fn running_case(&self, scenario: Scenario) {
        let socket = UnixListener::bind(self.path.with_extension("sock")).unwrap();
        let started = self.send(prompt()).await;
        let Ending::Started { turn_id, .. } = started else {
            panic!("{started:?}")
        };
        let (peer, _) = socket.accept().await.unwrap();
        if matches!(scenario, Scenario::ForkAfterDisconnect) {
            use provider_session_machines::session_lifecycle_machine::SessionLifecycle;
            let mut snapshots = self
                .supervisor
                .session_owner_for(self.parent)
                .unwrap()
                .snapshots();
            drop(peer);
            snapshots
                .wait_for(|s| matches!(s.lifecycle, SessionLifecycle::NotLoaded { .. }))
                .await
                .expect("the disconnected owner stopped before unloading");
            let request = (self.command)(fork());
            let answer = self
                .service
                .submit_command(self.driver, request.clone())
                .await;
            self.assert_fork_refusal(&request, answer, Reason::ForkUnavailable)
                .await;
            self.assert_no_fork_sent();
            return;
        }
        if matches!(scenario, Scenario::CompactRefusal) {
            // Enter the real adapter directly while the owner is busy, past
            // the command service's early TurnRunning check.
            let answer = self
                .adapter
                .compact_session(self.key, &turn_id, CommandSender::LocalOwner)
                .await;
            assert_eq!(answer, CompactOutcome::Refused(Reason::TurnRunning));
        }
        if matches!(scenario, Scenario::FreshCompactWhileBusy) {
            // A fresh compaction names its own turn, distinct from the busy one.
            let proposed = self.writer.mint_event_id().as_str().parse().unwrap();
            assert_ne!(turn_id, proposed);
            let answer = self
                .adapter
                .compact_session(self.key, &proposed, CommandSender::LocalOwner)
                .await;
            assert_eq!(answer, CompactOutcome::Refused(Reason::TurnRunning));
            assert_eq!(
                fixture::frames(self.path)
                    .iter()
                    .filter(|f| f["method"] == "session/prompt")
                    .count(),
                1
            );
        }
        let queued = self
            .send(Action::QueuePrompt {
                parts: vec![PromptPart::Text {
                    text: "kept".into(),
                }],
                settings: PromptSettings::unchanged(),
            })
            .await;
        assert!(matches!(queued, Ending::Queued { .. }), "{queued:?}");
        drop(peer);
        let answer = self.send(Action::CloseSession).await;
        assert!(matches!(answer, Ending::Closed { .. }), "{answer:?}");
        let waiting = self.writer.waiting_prompts(self.key).await.unwrap().entries;
        assert_eq!(waiting.len(), 1);
        assert_eq!(waiting[0].state, WaitingState::Paused);
        assert_eq!(
            fixture::frames(self.path)
                .iter()
                .filter(|frame| frame["method"] == "session/prompt")
                .count(),
            1
        );
    }

    async fn queued_save(&self, scenario: Scenario) {
        let request = (self.command)(fork());
        {
            let submission = self.service.submit_command(self.driver, request.clone());
            tokio::pin!(submission);
            tokio::select! {
                result=&mut submission=>panic!("answered before commit {result:?}"),
                ()=self.steps.saving.notified()=>{}
            }
            if matches!(scenario, Scenario::FinalSaveDeadline) {
                self.clock.advance(Duration::from_secs(60)).unwrap();
                assert!(matches!(
                    submission.await,
                    CommandResponse::Answered {
                        ending: Ending::MayHaveHappened { .. },
                        ..
                    }
                ));
            }
        }
        self.steps
            .release
            .lock()
            .unwrap()
            .take()
            .unwrap()
            .send(())
            .unwrap();
        self.assert_saved_fork(request).await;
    }

    async fn lost_register(&mut self) {
        let socket = UnixListener::bind(self.path.with_extension("sock")).unwrap();
        let slot = self.supervisor.registration_slot();
        let (arrived, release) = slot.get().unwrap().hold_before_initial_register_for_test();
        let request = (self.command)(fork());
        let (answer, ()) = tokio::join!(
            self.service.submit_command(self.driver, request.clone()),
            async {
                arrived.await.unwrap();
                let owner = self
                    .central
                    .host
                    .central(&self.central.organization_id)
                    .await
                    .unwrap();
                let mut held = owner
                    .runtime()
                    .pause_points()
                    .hold_central(fleet_runtime::PausePoint::BeforeSessionTransaction);
                release.send(()).unwrap();
                held.until_held().await;
                // Retire the exact Mac carrier. Stopping the server here would
                // wait for the very Central transaction held by this test.
                let calls = self.mac.system.central_calls();
                let link = calls.registered_link().unwrap();
                let mut changes = calls.subscribe_registered_link();
                calls.request_retirement(&link);
                while calls.registered_link().ok().as_ref() == Some(&link) {
                    changes.changed().await.unwrap();
                }
                held.release();
                self.clock.advance(Duration::from_secs(60)).unwrap();
            }
        );
        assert!(matches!(
            answer,
            CommandResponse::Answered {
                ending: Ending::MayHaveHappened { .. },
                ..
            }
        ));
        self.assert_hidden().await;
        await_reconnect(self.mac, self.clock).await;
        drop(socket.accept().await.unwrap());
        // The agent closes the copy before the task persists its final answer.
        self.await_fork_refusal(&request).await;
        assert_eq!(
            fixture::frames(self.path).last().unwrap()["method"],
            "session/close"
        );
        self.assert_hidden().await;
        assert!(
            central_rows(self.central, "child-session")
                .await
                .iter()
                .all(|row| row[0] == central_storage::SqlValue::Text("ended".into()))
        );
    }

    async fn revoked(&self) {
        use central_storage::{
            AlarmUpdate, BatchOutcome, GuardedStatement, RowExpectation, SqlValue, Statement,
            StatementBatch,
        };
        let id = self
            .supervisor
            .registration_slot()
            .get()
            .unwrap()
            .registered_central_session_id(self.parent)
            .await
            .unwrap()
            .unwrap();
        let result=self.central.host.central(&self.central.organization_id).await.unwrap().runtime().statement_host().run_batch(StatementBatch{
            statements:vec![GuardedStatement{
                statement:Statement{sql:"UPDATE actor_machine_sessions SET session_state='ended',settled_cause='revoked',settled_at=registered_at WHERE central_session_id=?",
                    args:vec![SqlValue::Text(id.to_string())]},
                expect:RowExpectation::Exactly(1),
            }],alarm:AlarmUpdate::Unchanged
        }).await.unwrap();
        assert!(matches!(result, BatchOutcome::Applied { .. }));
        let request = (self.command)(Action::ArchiveSession);
        let reply = self
            .service
            .submit_command(self.driver, request.clone())
            .await;
        assert!(
            matches!(
                reply,
                CommandResponse::Answered {
                    ending: Ending::Refused {
                        reason: Reason::SessionEnded,
                        ..
                    },
                    ..
                }
            ),
            "{reply:?}"
        );
        assert!(
            self.directory
                .history(&request.address.session_id)
                .await
                .is_none()
        );
        let row = self
            .writer
            .receipt(self.key, request.request_id.as_str())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.refusal, Some(Reason::SessionEnded));
    }

    async fn native(&self) {
        let directory = self.directory;
        let supervisor = self.supervisor;
        let writer = self.writer;
        let mut request = (self.command)(fork());
        use collaboration_protocol::{
            ConversationCreateRequest, OperationId, ProviderRequestedSettings,
        };
        use switchboard_session_calls::{CommandEnding, CommandRefusalCode};
        use switchboard_session_ports::SessionCommandPort;
        use switchboard_session_read_service::ReadSessionDirectory;
        use switchboard_session_registration::{
            OperatorWorkspaceSelection, ProviderStartAuthority,
        };
        let mut record = directory
            .saved_session(&request.address.session_id)
            .await
            .unwrap();
        let id: workspace_ids::SessionId = "native-parent".parse().unwrap();
        record.target.endpoint.endpoint_id = "codex-local".to_string().try_into().unwrap();
        record.target.session_id = id.as_str().to_string().try_into().unwrap();
        record.resume.requested_mode = Some("auto".into());
        let target = record.target.clone();
        {
            use switchboard_session_command_service::CommandAgentPort;
            let native = switchboard_session_log::SessionLogKey::for_hub_session(
                &String::from(target.endpoint.service_id.clone()),
                "codex-local",
                id.as_str(),
            );
            let view = self
                .adapter
                .capabilities_for_client(&native, true, true, true)
                .await
                .unwrap();
            assert!(view.working_directory.is_none());
            assert_eq!(
                view.agent_program,
                switchboard_session_payloads::session_client::AgentProgram::Codex
            );
            assert_eq!(
                self.adapter.working_directory(&native).await,
                switchboard_session_command_service::SessionFolder::Missing
            );
            use switchboard_session_payloads::session_client::{ActionAvailability, ActionReason};
            for (driver, owner, reason) in [
                (false, true, ActionReason::NotDriver),
                (true, false, ActionReason::NotOwner),
            ] {
                let view = self
                    .adapter
                    .capabilities_for_client(&native, driver, owner, true)
                    .await
                    .unwrap();
                for action in [view.can.change_settings, view.can.find_files, view.can.fork] {
                    assert_eq!(action, ActionAvailability::No(reason));
                }
            }
        }
        let start = ConversationCreateRequest {
            operation_id: OperationId::generate(),
            endpoint: target.endpoint.clone(),
            generation: None,
            working_directory: record.working_directory.clone(),
            created_by: record.created_by.clone(),
            approver: record.approver.clone(),
            requested_policy: record.requested_policy.clone(),
            settings: Some(ProviderRequestedSettings {
                mode: Some("auto".into()),
                ..Default::default()
            }),
            work_roots: Vec::new(),
            target_machine_id: None,
            full_access_approval_id: None,
        };
        let workspace = super::SESSION_WORKSPACE
            .parse::<workspace_ids::WorkspaceId>()
            .unwrap();
        let registrar = supervisor.registration_slot();
        let registrar = registrar.get().unwrap();
        let admitted = registrar
            .admit_fixture_start(
                start,
                ProviderStartAuthority::Operator {
                    workspace: OperatorWorkspaceSelection::Named(workspace.clone()),
                },
            )
            .unwrap();
        let (_, registration) = registrar.prepare_start(admitted).await.unwrap();
        registration
            .with_record(move |_, _| record)
            .register_opening(target.clone(), &tokio_util::sync::CancellationToken::new())
            .await
            .unwrap();
        let key = directory.locate(&id).await.unwrap().log_key;
        let central = registrar
            .registered_central_session_id(&target)
            .await
            .unwrap()
            .unwrap();
        writer
            .ensure_session(&switchboard_session_log::SessionLogSessionInput {
                session_key: key.clone(),
                agent_kind: None,
                agent_session_id: Some(id.to_string()),
            })
            .await
            .unwrap();
        writer
            .bind_registration(&key, &central, Some(&workspace))
            .await
            .unwrap();

        request.address.session_id = id;
        let result = self
            .service
            .submit_command(self.driver, request.clone())
            .await;
        assert!(matches!(
            result,
            CommandResponse::Answered {
                ending: CommandEnding::Refused {
                    reason: CommandRefusalCode::ForkUnsupported,
                    ..
                },
                ..
            }
        ));
        let rows = writer
            .request_events(&key, request.request_id.as_str())
            .await
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert!(matches!(
            rows[0].record.payload,
            switchboard_session_log::SessionLogEventPayload::Command {
                command: switchboard_session_log::CommandEvent::Refused { .. }
            }
        ));
    }
}
