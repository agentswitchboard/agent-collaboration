use super::{
    Action, CommandRequest, CommandResponse, Ending, ExternalProviderSupervisor, ManualClock,
    Mutex, ProviderOperationStore, ProviderRegistrationState, ReadSessionDirectory, Scenario,
    SessionCommandPort, SessionCommandService, SessionLogWriter, SessionMcpTokenRegistry,
    SessionRef, StoredSessionReadDirectory, daily_driver_fixture as fixture, run,
};
use central_storage::{SqlValue, Statement};
use collaboration_central_tokio::test_support::MachineLinkFixture;
use std::{path::Path, time::Duration};
use switchboard_message_system::{MessageSystemStatus, test_support::RunningFixtureMac};
use switchboard_session_ports::VerifiedReadPrincipal;
use tokio::net::UnixListener;

#[tokio::test]
async fn stopping_the_command_owner_cancels_an_unanswered_fork() {
    Box::pin(run(Scenario::HeldFork)).await;
}
#[tokio::test]
async fn a_two_minute_agent_reply_registers_and_preserves_the_child() {
    Box::pin(run(Scenario::LateAgent)).await;
}
#[tokio::test]
async fn a_refused_registration_never_exposes_the_child() {
    Box::pin(run(Scenario::RefusedFork)).await;
}
#[tokio::test]
async fn offline_before_register_waits_and_registers_once_on_reconnect() {
    Box::pin(run(Scenario::DroppedLink)).await;
}
#[tokio::test]
async fn a_saved_close_stays_closed_when_the_agent_does_not_answer() {
    Box::pin(run(Scenario::HeldClose)).await;
}
#[tokio::test]
async fn archive_retries_when_the_link_is_down_at_end() {
    Box::pin(run(Scenario::ArchiveOffline)).await;
}
#[tokio::test]
async fn an_end_reply_lost_after_central_commit_recovers_by_catch_up() {
    Box::pin(run(Scenario::LostEnd)).await;
}

pub(super) struct Case<'a> {
    pub steps: &'a super::settlement::ForkSteps,
    pub adapter: &'a super::HostSessionCommandAdapter,
    pub central: &'a mut MachineLinkFixture,
    pub mac: &'a RunningFixtureMac,
    pub clock: &'a ManualClock,
    pub store: &'a Mutex<ProviderOperationStore>,
    pub parent: &'a SessionRef,
    pub directory: &'a StoredSessionReadDirectory,
    pub path: &'a Path,
    pub supervisor: &'a ExternalProviderSupervisor,
    pub service: &'a SessionCommandService,
    pub writer: &'a SessionLogWriter,
    pub driver: &'a VerifiedReadPrincipal,
    pub key: &'a switchboard_session_log::SessionLogKey,
    pub command: &'a (dyn Fn(Action) -> CommandRequest + Sync),
}

impl Case<'_> {
    /// Subscribe before reading the log so a commit racing the read cannot be missed.
    pub(super) async fn wait_for_saved(
        &self,
        matches: impl Fn(&switchboard_session_log::StoredSessionLogEvent) -> bool,
    ) {
        use switchboard_session_events::SessionLiveChange;
        let mut changes = self.writer.subscribe_live(self.key).unwrap().changes;
        let saved = self
            .writer
            .durable_cut(self.key, 0)
            .await
            .unwrap()
            .expect("parent log");
        if saved.events.iter().any(&matches) {
            return;
        }
        loop {
            let entry = changes.recv().await.expect("parent log subscription");
            if let SessionLiveChange::Saved(row) = entry.change()
                && matches(row)
            {
                return;
            }
        }
    }

    pub async fn send(&self, action: Action) -> Ending {
        submit(self.service, self.driver, (self.command)(action)).await
    }

    pub async fn check(&mut self, scenario: Scenario) {
        match scenario {
            Scenario::SideQuestion { .. } => {
                assert!(Box::pin(inline_question::check(self)).await.is_ok())
            }
            Scenario::SideKeep => Box::pin(side_session::check(self, true)).await,
            Scenario::SideDispose => {
                let deleted = UnixListener::bind(self.path.with_extension("sock")).unwrap();
                // Disposal returns after the store commit. Observe the asynchronous peer cleanup too.
                tokio::join!(Box::pin(side_session::check(self, false)), async {
                    drop(deleted.accept().await.unwrap().0);
                });
                let frames = fixture::frames(self.path);
                let deletions: Vec<_> = frames
                    .iter()
                    .filter(|f| f["method"] == "session/delete")
                    .collect();
                assert_eq!(deletions.len(), 1);
                assert_eq!(deletions[0]["params"]["sessionId"], "child-session");
            }
            Scenario::LoadDuringClose(path) => self.load_during_close(path).await,
            Scenario::ManagedFork
            | Scenario::ManagedCompact
            | Scenario::ManagedColdControl
            | Scenario::ManagedLostPlacement => self.managed_restart(scenario).await,
            Scenario::HeldClose => self.close_deadline().await,
            Scenario::ForkFailure(failure) => self.check_fork_failure(failure).await,
            Scenario::RefusedFork => self.refused_registration().await,
            Scenario::HeldFork | Scenario::LateAgent | Scenario::AgentCallerDropped => {
                Box::pin(self.wait_for_agent(scenario)).await
            }
            Scenario::LateFork
            | Scenario::DroppedLink
            | Scenario::RegistrationCallerDropped
            | Scenario::OfflineCallerDropped => self.wait_for_registration(scenario).await,
            Scenario::ChildBindingDeadline
            | Scenario::FinalSaveFailed
            | Scenario::BindingCallerDropped
            | Scenario::SaveCallerDropped => Box::pin(self.wait_for_local_save(scenario)).await,
            Scenario::ArchiveOffline | Scenario::LostEnd => self.archive(scenario).await,
            Scenario::ForkAfterClose
            | Scenario::ForkAfterArchive
            | Scenario::ForkAfterDisconnect
            | Scenario::FinalSaveDeadline
            | Scenario::FinalSaveDropped
            | Scenario::LostRegister
            | Scenario::CloseDrain
            | Scenario::RevokedArchive
            | Scenario::CompactRefusal
            | Scenario::FreshCompactWhileBusy
            | Scenario::NativeFork => Box::pin(self.check_settlement(scenario)).await,
            Scenario::CompactFailure | Scenario::PromptTrace => {
                super::compaction::check(self, scenario).await
            }
        }
    }

    async fn close_deadline(&self) {
        let socket = UnixListener::bind(self.path.with_extension("sock")).unwrap();
        let wait = self.send(Action::CloseSession);
        tokio::pin!(wait);
        let (peer, _) = tokio::select! {
            result=&mut wait=>panic!("answered before the agent received the request: {result:?}"),
            peer=socket.accept()=>peer.unwrap(),
        };
        self.clock.advance(Duration::from_secs(30)).unwrap();
        assert!(matches!(wait.await, Ending::Closed { .. }));
        drop(peer);
    }

    pub(super) fn child(&self) -> SessionRef {
        SessionRef {
            endpoint: self.parent.endpoint.clone(),
            session_id: "child-session".to_owned().try_into().unwrap(),
        }
    }

    pub(super) async fn withdraw_workspace(&self) {
        use central_storage::{AlarmUpdate, GuardedStatement, RowExpectation, StatementBatch};
        let result=self.central.host.central(&self.central.organization_id).await.unwrap().runtime()
                    .statement_host().run_batch(StatementBatch{
                        statements:vec![GuardedStatement{
                            statement:Statement{sql:"UPDATE login_machine_allowances SET state='withdrawn' WHERE machine_id=? AND workspace_id=?",
                                args:vec![SqlValue::Text((self.command)(Action::CloseSession).address.machine_id.to_string()),SqlValue::Text(super::SESSION_WORKSPACE.to_owned())]},
                            expect:RowExpectation::Exactly(1),
                        }],alarm:AlarmUpdate::Unchanged
                    }).await.unwrap();
        assert!(matches!(
            result,
            central_storage::BatchOutcome::Applied { .. }
        ));
    }
    async fn refused_registration(&self) {
        let slot = self.supervisor.registration_slot();
        let registrar = slot.get().unwrap();
        let (arrived, release) = registrar.hold_before_initial_register_for_test();
        let child = self.child();
        let request = (self.command)(Action::ForkSession { cut_item_id: None });
        let (answer, ()) = tokio::join!(
            self.service.submit_command(self.driver, request.clone()),
            async {
                arrived.await.unwrap();
                self.withdraw_workspace().await;
                release.send(()).unwrap();
            }
        );
        self.assert_fork_refusal(&request, answer, super::Reason::ForkRefused)
            .await;
        assert!(central_rows(self.central, "child-session").await.is_empty());
        assert!(matches!(
            self.store
                .lock()
                .await
                .provider_registration_state(&child)
                .await
                .unwrap(),
            Some(ProviderRegistrationState::Ended {
                ending: switchboard_session_store_contracts::ProviderSessionEnding::Unbound,
                ..
            })
        ));
        assert_eq!(
            self.store
                .lock()
                .await
                .list_sessions(&child.endpoint)
                .await
                .unwrap()
                .len(),
            1
        );
        self.assert_hidden().await;
        assert!(matches!(
            self.send(Action::RenameSession {
                title: "after refusal".into()
            })
            .await,
            Ending::Renamed { .. }
        ));
        assert_eq!(
            fixture::frames(self.path).last().unwrap()["method"],
            "session/close"
        );
    }

    pub(super) async fn assert_hidden(&self) {
        let child_id = "child-session".parse().unwrap();
        assert!(self.directory.locate(&child_id).await.is_none());
        assert!(self.directory.history(&child_id).await.is_none());
        let mut prompt = (self.command)(Action::AutoPrompt {
            parts: vec![super::PromptPart::Text {
                text: "never".into(),
            }],
            settings: super::PromptSettings::unchanged(),
        });
        prompt.address.session_id = child_id;
        assert!(matches!(
            self.service.submit_command(self.driver, prompt).await,
            CommandResponse::Refused
        ));
    }

    async fn archive(&mut self, scenario: Scenario) {
        let slot = self.supervisor.registration_slot();
        let registrar = slot.get().unwrap();
        let request = (self.command)(Action::ArchiveSession);
        let id = request.address.session_id.clone();
        if matches!(scenario, Scenario::ArchiveOffline) {
            let (arrived, release) = registrar.hold_before_archive_for_test();
            let (answer, ()) =
                tokio::join!(submit(self.service, self.driver, request.clone()), async {
                    arrived.await.unwrap();
                    take_down(self.central, self.mac).await;
                    release.send(()).unwrap();
                });
            assert!(
                matches!(answer, Ending::MayHaveHappened { .. }),
                "{answer:?}"
            );
            assert!(matches!(
                self.store
                    .lock()
                    .await
                    .provider_registration_state(self.parent)
                    .await
                    .unwrap(),
                Some(ProviderRegistrationState::Registered { .. })
            ));
            reconnect(self.central, self.mac, self.clock).await;
            assert!(matches!(
                self.send(Action::ArchiveSession).await,
                Ending::Archived { .. }
            ));
        } else {
            let (delivered, _release) = registrar.hold_end_reply_for_test();
            tokio::select! {
                result=submit(self.service,self.driver,request.clone())=>panic!("unexpected delivery: {result:?}"),
                result=delivered=>result.unwrap()
            }
            assert_eq!(
                central_rows(self.central, "main-session").await[0][0],
                SqlValue::Text("ended".into())
            );
            let mut commits = self.store.lock().await.subscribe_commits();
            self.clock.advance(Duration::from_secs(30)).unwrap();
            while self.directory.archived(&id).await.is_none() {
                commits.changed().await.unwrap();
            }
            assert!(matches!(
                submit(self.service, self.driver, request).await,
                Ending::Archived { .. }
            ));
        }
        assert_eq!(registrar.end_calls_for_test(), 1);
        let rows = central_rows(self.central, "main-session").await;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0][0], SqlValue::Text("ended".into()));
    }
}

async fn submit(
    service: &SessionCommandService,
    driver: &VerifiedReadPrincipal,
    request: CommandRequest,
) -> Ending {
    let CommandResponse::Answered { ending, .. } = service.submit_command(driver, request).await
    else {
        panic!("not admitted")
    };
    ending
}

pub(super) async fn central_rows(central: &MachineLinkFixture, agent: &str) -> Vec<Vec<SqlValue>> {
    central.host.central(&central.organization_id).await.unwrap().runtime().statement_host().read(Statement{
        sql:"SELECT session_state,session_kind,creator_kind FROM actor_machine_sessions WHERE launch_agent_session_id=?",
        args:vec![SqlValue::Text(agent.into())],
    }).await.unwrap().rows
}

pub(super) async fn check_child(
    central: &MachineLinkFixture,
    id: &workspace_ids::CentralSessionId,
    tokens: &SessionMcpTokenRegistry,
    path: &Path,
    active: Option<&SessionRef>,
) {
    use collaboration_contracts::{McpTokenAuthOutcome, SessionMcpTokenAuthenticator};
    let frames = fixture::frames(path);
    let auth = |i: usize| {
        tokens.authenticate(
            frames[i]["params"]["mcpServers"][0]["headers"][0]["value"]
                .as_str()
                .unwrap()
                .strip_prefix("Bearer ")
                .unwrap(),
        )
    };
    assert!(matches!(auth(1), McpTokenAuthOutcome::Rejected));
    if let Some(child) = active {
        assert_eq!(auth(2), McpTokenAuthOutcome::Authenticated(child.clone()));
    }
    assert!(
        central
            .host
            .list_registered_sessions_for_test(&central.organization_id)
            .await
            .unwrap()
            .contains(id)
    );
    assert_eq!(
        central_rows(central, "child-session").await,
        vec![vec![
            SqlValue::Text("active".into()),
            SqlValue::Text("ordinary".into()),
            SqlValue::Text("operator".into())
        ]]
    );
}

pub(super) async fn take_down(central: &mut MachineLinkFixture, mac: &RunningFixtureMac) {
    central.interrupt_link().await.unwrap();
    mac.system
        .status()
        .wait_for(|s| s.status == MessageSystemStatus::Connecting)
        .await
        .unwrap();
    assert!(mac.system.central_calls().registered_link().is_err());
}

pub(super) async fn reconnect(
    central: &mut MachineLinkFixture,
    mac: &RunningFixtureMac,
    clock: &ManualClock,
) {
    central.resume_link().await.unwrap();
    await_reconnect(mac, clock).await;
}

pub(super) async fn await_reconnect(mac: &RunningFixtureMac, clock: &ManualClock) {
    let calls = mac.system.central_calls();
    use router_clock::RuntimeClock as _;
    use switchboard_message_system::test_support::DriverWait;
    let mut registration = calls.subscribe_registered_link();
    let mut driver = mac.driver_waits.clone();
    while calls.registered_link().is_err() {
        // Advance only the backoff the driver actually parked on, never during I/O.
        let wait = *driver.borrow_and_update();
        if let DriverWait::SocketlessRetry { until } | DriverWait::RegistrationRetry { until } =
            wait
            && until > clock.monotonic_now()
        {
            clock
                .advance(until.saturating_duration_since(clock.monotonic_now()))
                .unwrap();
        }
        tokio::select! {
            changed = registration.changed() => changed.expect("registration watch closed"),
            changed = driver.changed() => changed.expect("link driver stopped"),
        }
    }
}

pub(super) async fn pinned_parent(
    supervisor: &ExternalProviderSupervisor,
    directory: &StoredSessionReadDirectory,
    parent: &workspace_ids::SessionId,
) {
    use collaboration_protocol::{
        ConversationCreateRequest, OperationId, ProviderRequestedSettings,
    };
    use switchboard_session_registration::{OperatorWorkspaceSelection, ProviderStartAuthority};
    let mut record = directory.saved_session(parent).await.unwrap();
    let pin = "019abcde-f001-7a23-8b45-6789abcdef29".parse().unwrap();
    record.target.endpoint.endpoint_id = "antigravity-local".to_owned().try_into().unwrap();
    record.target.session_id = "pinned-parent".to_owned().try_into().unwrap();
    record.antigravity_account_id = Some(pin);
    record.resume.requested_mode = Some("auto".into());
    let saved = record.clone();
    let target = record.target.clone();
    let start = ConversationCreateRequest {
        session_kind: None,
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

    let stopped = tokio_util::sync::CancellationToken::new();
    let opening = registrar.prepare_owner_fork(&saved).await.unwrap();
    let mut child = target;
    child.session_id = "pinned-child".to_owned().try_into().unwrap();
    opening.register_opening(child, &stopped).await.unwrap();
    let loaded = directory
        .saved_session(&"pinned-child".parse().unwrap())
        .await
        .unwrap();
    assert_eq!(loaded.antigravity_account_id, Some(pin));
}

#[path = "daily_inline_question.rs"]
mod inline_question;

#[path = "daily_commands/daily_side_session_test.rs"]
mod side_session;
