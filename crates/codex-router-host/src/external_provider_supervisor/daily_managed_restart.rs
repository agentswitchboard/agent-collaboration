//! A cold managed pool has durable pins and no worker placements.
use super::{
    Action, Arc, DriverScenario, Ending, ExternalProviderRuntime, ExternalProviderSupervisor,
    ManualClock, McpHttpServer, Mutex, PromptPart, PromptSettings, ProviderModelPicker,
    ProviderOperationStore, Scenario, SessionMcpTokenRegistry, faults::Case, run,
};
use crate::external_provider_runtime::acp_scripted_fixture::AcpFixtureScript;
use crate::{
    claude_managed_workers::{ClaudeProgram, older_claude_sessions},
    external_provider_supervisor::ManagedEndpointBoot,
    harness_accounts_managed::ManagedHarnessAccounts,
    managed_worker_start::{AccountProgram, ManagedWorkers, PreparedProgram, WorkerTemplate},
};
use collaboration_protocol::ProviderBindingIdentity;
use serde_json::json;
use std::path::Path;
use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfile, AccountProfileId, AccountProfileStorePort,
    CreditUsagePolicy, HarnessAuthMethod, PrincipalSlotId, ProfileAdminStatus,
};
use switchboard_session_events::ProviderSessionEventHub;
use switchboard_session_ports::SessionCommandPort;

#[tokio::test]
async fn managed_claude_after_restart_forks_without_loading_the_parent() {
    Box::pin(run(Scenario::ManagedFork)).await
}
#[tokio::test]
async fn managed_claude_after_restart_restores_before_compact() {
    Box::pin(run(Scenario::ManagedCompact)).await
}

#[tokio::test]
async fn managed_claude_without_placement_closes_and_reopens() {
    Box::pin(run(Scenario::ManagedLostPlacement)).await
}

#[tokio::test]
async fn managed_claude_after_restart_closes_and_reopens() {
    Box::pin(run(Scenario::ManagedColdControl)).await
}

fn profile() -> AccountProfileId {
    AccountProfileId::new_v7(1, [7; 10])
}
fn restored_script(path: &Path, scenario: DriverScenario) -> crate::ExternalProviderLaunch {
    let modes = json!({"currentModeId":"plan","availableModes":[{"id":"plan","name":"Plan"}]});
    let start=AcpFixtureScript::new()
        .expect_request("init","initialize",json!({}))
        .respond("init",json!({"protocolVersion":1,"agentCapabilities":{"loadSession":true,"mcpCapabilities":{"http":true},"sessionCapabilities":{"fork":{},"close":{},"additionalDirectories":{}}}}));
    if let DriverScenario::Case(Scenario::LoadDuringClose(case)) = scenario {
        return case.script(start, modes, path);
    }
    if matches!(
        scenario,
        DriverScenario::Case(Scenario::ManagedColdControl)
            | DriverScenario::InterruptedOpenArchive
            | DriverScenario::InterruptedArchive
    ) {
        return start
            .record_diagnostics(path.with_extension("error"))
            .launch();
    }
    let (script, target) = if matches!(scenario, DriverScenario::Case(Scenario::ManagedFork)) {
        (
            start
                .expect_recorded_request(
                    "fork",
                    "session/fork",
                    json!({"sessionId":"main-session"}),
                    path,
                )
                .respond("fork", json!({"sessionId":"child-session"}))
                .expect_recorded_request(
                    "child",
                    "session/load",
                    json!({"sessionId":"child-session"}),
                    path,
                )
                .respond("child", json!({"modes":modes})),
            "child-session",
        )
    } else {
        (
            start
                .expect_recorded_request(
                    "load",
                    "session/load",
                    json!({"sessionId":"main-session"}),
                    path,
                )
                .respond("load", json!({"modes":modes})),
            "main-session",
        )
    };
    script
        .expect_recorded_request(
            "prompt",
            "session/prompt",
            json!({"sessionId":target}),
            path,
        )
        .respond("prompt", json!({"stopReason":"end_turn"}))
        .wait_for_socket_signal(&path.with_extension("sock"))
        .record_diagnostics(path.with_extension("error"))
        .launch()
}

// The scripted ACP peer implements the annotated Claude protocol. It is not
// the installed vendor binary that launch qualification inspects.
struct ScriptedClaude(ClaudeProgram);
impl AccountProgram for ScriptedClaude {
    const HARNESS: AccountHarnessKind = AccountHarnessKind::Claude;
    type Spec = claude_account_adapter::ClaudeLaunchSpec;
    fn prepare(
        &self,
        profile: AccountProfileId,
    ) -> futures_util::future::BoxFuture<
        '_,
        Result<Self::Spec, switchboard_account_controller::StartAttemptError<String>>,
    > {
        self.0.prepare(profile)
    }
    fn launch<'a>(
        &'a self,
        template: &'a WorkerTemplate,
        spec: &'a Self::Spec,
    ) -> futures_util::future::BoxFuture<'a, Result<PreparedProgram, String>> {
        Box::pin(async move {
            let mut launch = template.launch.clone();
            crate::apply_claude_launch_spec(&mut launch, spec).map_err(|e| e.to_string())?;
            let behavior: Arc<dyn acp_client_runtime::ProviderBehavior> =
                Arc::new(acp_provider_adapters::ClaudeAcpBehavior::new(
                    acp_provider_adapters::ClaudeSkillSource::Annotated,
                ));
            Ok((launch, behavior))
        })
    }
    fn epoch(spec: &Self::Spec) -> switchboard_account_contracts::DoorEpoch {
        ClaudeProgram::epoch(spec)
    }
    fn confirm(&self, spec: &Self::Spec) -> Result<(), String> {
        self.0.confirm(spec)
    }
    fn fail(&self, spec: &Self::Spec) -> Result<(), String> {
        self.0.fail(spec)
    }
}

pub(super) struct Boot<'a> {
    pub path: &'a Path,
    pub binding: &'a ProviderBindingIdentity,
    pub machine: workspace_ids::MachineId,
    pub store: Arc<Mutex<ProviderOperationStore>>,
    pub hub: Arc<ProviderSessionEventHub>,
    pub clock: Arc<ManualClock>,
    pub server: &'a str,
}

impl Boot<'_> {
    pub async fn start(
        &self,
        scenario: DriverScenario,
        restart: bool,
        tokens: Arc<SessionMcpTokenRegistry>,
    ) -> Arc<ExternalProviderSupervisor> {
        let root = self.path.parent().unwrap();
        let first = super::script(self.path, scenario);
        let mut launch = if restart
            && matches!(
                scenario,
                DriverScenario::Case(Scenario::ForkFailure(
                    super::fork_reasons::Failure::NoRegistrar
                ))
            ) {
            super::fork_reasons::unregistered_peer(self.path)
        } else if restart {
            restored_script(self.path, scenario)
        } else {
            first
        };
        let endpoint: message_board::SessionEndpointRef =
            serde_json::to_value(&self.binding.endpoint)
                .and_then(serde_json::from_value)
                .unwrap();
        let managed = scenario.uses_managed_account();
        if managed {
            let owner: workspace_ids::PersonId =
                "019abcde-f001-7a23-8b45-6789abcdef20".parse().unwrap();
            codex_router_test_support::global_claude_fixture::declare_signed_in_claude_fixture(
                root,
                &mut launch.environment,
            )
            .unwrap();
            let pins = crate::ProviderSessionAccountPinStore::new(
                self.store.clone(),
                self.binding.endpoint.service_id.clone(),
                self.machine.clone(),
            );
            let accounts = crate::harness_accounts_composition::compose_host_accounts(
                root,
                &crate::HarnessDefaultHomes::beside_codex_home(&root.join("codex")).unwrap(),
                self.clock.clone(),
                pins,
                Arc::default(),
                crate::HarnessCliPaths {
                    claude: Some(root.join("global-claude-fixture/claude")),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
            if !restart {
                accounts
                    .controller()
                    .store()
                    .save_profile(&AccountProfile {
                        profile_id: profile(),
                        label: "fork-profile".to_owned().try_into().unwrap(),
                        harness: AccountHarnessKind::Claude,
                        owner_person_id: owner.clone(),
                        auth_method: HarnessAuthMethod::OAuth,
                        local_principal_digest: None,
                        admin_status: ProfileAdminStatus::Enabled,
                        credit_usage_policy: CreditUsagePolicy::Disallow,
                        weekly_quota_floor_bps: None,
                        created_at_ms: 1,
                        updated_at_ms: 1,
                        principal_slot_id: Some(PrincipalSlotId::new_v7(1, [7; 10])),
                    })
                    .await
                    .unwrap();
            }
            let template = WorkerTemplate {
                provider: collaboration_protocol::ProviderKind::ClaudeCode,
                has_stdio_bridge: false,
                launch: launch.clone(),
                servers: vec![McpHttpServer::new("router-session", self.server.to_owned())],
                hub: self.hub.clone(),
                hub_endpoint: endpoint.clone(),
                clock: self.clock.clone(),
                endpoint_id: "claude-local".into(),
            };
            let boot = ManagedEndpointBoot {
                harness: AccountHarnessKind::Claude,
                older: older_claude_sessions(&template, Ok(launch), None),
                clock: self.clock.clone(),
                accounts: Arc::new(ManagedHarnessAccounts::new(
                    accounts.clone(),
                    accounts.claude.clone(),
                    owner.clone(),
                    self.clock.clone(),
                )),
                fences: accounts.claude.fences(),
                plugins: None,
                starter: Arc::new(ManagedWorkers {
                    accounts: accounts.clone(),
                    program: ScriptedClaude(ClaudeProgram {
                        accounts: accounts.clone(),
                        owner,
                    }),
                    template,
                }),
                machine: self.machine.clone(),
                login_changes: accounts.claude_login_changes.clone(),
                retired: tokio_util::sync::CancellationToken::new(),
            };
            return Arc::new(
                ExternalProviderSupervisor::new_with_managed_endpoints(
                    Vec::new(),
                    vec![(self.binding.clone(), boot)],
                    self.store.clone(),
                    Some(self.hub.clone()),
                    None,
                    self.clock.clone(),
                    tokens,
                )
                .unwrap(),
            );
        }
        let runtime = ExternalProviderRuntime::initialize_with_mcp_http_and_hub(
            launch,
            ProviderModelPicker::Standard,
            vec![McpHttpServer::new("router-session", self.server.to_owned())],
            self.hub.clone(),
            endpoint,
            Arc::new(acp_provider_adapters::ClaudeAcpBehavior::new(
                acp_provider_adapters::ClaudeSkillSource::Annotated,
            )),
            self.clock.clone(),
        )
        .await
        .unwrap();
        let binding = runtime.into_binding(self.binding.clone());
        if matches!(
            scenario,
            DriverScenario::Case(Scenario::ForkFailure(
                super::fork_reasons::Failure::NoTokens
            ))
        ) {
            return Arc::new(
                ExternalProviderSupervisor::new_with_session_tokens(
                    vec![binding],
                    self.store.clone(),
                    Some(self.hub.clone()),
                    None,
                    self.clock.clone(),
                    tokens,
                )
                .unwrap(),
            );
        }
        Arc::new(
            ExternalProviderSupervisor::new_with_mcp_tokens(
                vec![binding],
                self.store.clone(),
                Some(self.hub.clone()),
                None,
                self.clock.clone(),
                tokens,
            )
            .unwrap(),
        )
    }
}

impl Case<'_> {
    async fn unbound_control(&self, scenario: Scenario) {
        use collaboration_contracts::ProviderConversationBackend;
        use switchboard_session_store_contracts::SessionDesiredState;
        if matches!(scenario, Scenario::ManagedLostPlacement) {
            assert!(self.supervisor.live_binding(self.parent).is_some());
            let closed = self.send(Action::CloseSession).await;
            assert!(matches!(closed, Ending::Closed { .. }), "{closed:?}");
            assert!(self.supervisor.live_binding(self.parent).is_none());
            let reopened = self.send(Action::ReopenSession).await;
            assert!(matches!(reopened, Ending::Reopened { .. }), "{reopened:?}");
        }
        let frames = super::daily_driver_fixture::frames(self.path);
        for close in [true, false] {
            assert!(self.supervisor.live_binding(self.parent).is_none());
            let answer = self
                .send(if close {
                    Action::CloseSession
                } else {
                    Action::ReopenSession
                })
                .await;
            assert!(
                matches!(
                    (close, &answer),
                    (true, Ending::Closed { .. }) | (false, Ending::Reopened { .. })
                ),
                "{answer:?}"
            );
            let mut store = self.store.lock().await;
            let state = store
                .session_record(self.parent)
                .await
                .unwrap()
                .unwrap()
                .desired_state;
            assert!(matches!(
                (close, state),
                (true, SessionDesiredState::Closed { .. }) | (false, SessionDesiredState::Open)
            ));
            assert_eq!(
                store.account_profile_pin(self.parent).await.unwrap(),
                Some(profile().as_uuid())
            );
            assert!(self.supervisor.live_binding(self.parent).is_none());
            assert_eq!(super::daily_driver_fixture::frames(self.path), frames);
        }
    }

    pub(super) async fn managed_restart(&self, scenario: Scenario) {
        if matches!(
            scenario,
            Scenario::ManagedColdControl | Scenario::ManagedLostPlacement
        ) {
            self.unbound_control(scenario).await;
            return;
        }
        let socket = tokio::net::UnixListener::bind(self.path.with_extension("sock")).unwrap();
        assert!(
            self.supervisor
                .session_capabilities(self.parent)
                .await
                .is_none()
        );
        let pin = Some(profile().as_uuid());
        assert_eq!(
            self.store
                .lock()
                .await
                .account_profile_pin(self.parent)
                .await
                .unwrap(),
            pin
        );
        if matches!(scenario, Scenario::ManagedFork) {
            let answer = self.send(Action::ForkSession { cut_item_id: None }).await;
            let Ending::Forked { child, .. } = answer else {
                panic!("{answer:?}")
            };
            assert_eq!(
                self.store
                    .lock()
                    .await
                    .account_profile_pin(&self.child())
                    .await
                    .unwrap(),
                pin
            );
            let mut prompt = (self.command)(Action::AutoPrompt {
                parts: vec![PromptPart::Text {
                    text: "child prompt".into(),
                }],
                settings: PromptSettings::unchanged(),
            });
            prompt.address.session_id = child.session_id;
            let reply = self.service.submit_command(self.driver, prompt).await;
            assert!(
                matches!(
                    reply,
                    super::CommandResponse::Answered {
                        ending: Ending::Started { .. },
                        ..
                    }
                ),
                "{reply:?}"
            );
            assert!(
                self.supervisor
                    .session_capabilities(&self.child())
                    .await
                    .is_some()
            );
        } else {
            let answer = self.send(Action::CompactSession).await;
            assert!(
                matches!(answer, Ending::CompactionStarted { .. }),
                "{answer:?}"
            );
        }
        tokio::select! {
            peer = socket.accept() => drop(peer.unwrap()),
            () = async {
                while !self.path.with_extension("error").exists() {
                    tokio::task::yield_now().await;
                }
            } => panic!("managed worker received an unexpected frame"),
        }
        let frames = super::daily_driver_fixture::frames(self.path);
        if matches!(scenario, Scenario::ManagedFork) {
            assert_eq!(frames[1]["method"], "session/fork");
            assert!(!frames.iter().any(|frame| frame["method"] == "session/load"
                && frame["params"]["sessionId"] == "main-session"));
        } else {
            assert_eq!(frames[1]["method"], "session/load");
            assert_eq!(
                frames.last().unwrap()["params"]["prompt"][0]["text"],
                "/compact"
            );
        }
    }
}
