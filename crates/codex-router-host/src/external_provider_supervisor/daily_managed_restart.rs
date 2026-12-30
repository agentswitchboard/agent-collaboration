//! A cold managed pool has durable pins and no worker placements.
use super::{
    Action, Arc, DriverScenario, Ending, ExternalProviderRuntime, ExternalProviderSupervisor,
    ManualClock, McpHttpServer, Mutex, PromptPart, PromptSettings, ProviderModelPicker,
    ProviderOperationStore, Scenario, SessionMcpTokenRegistry, faults::Case, run,
};
use crate::claude_managed_workers::{ClaudeWorkerTemplate, managed_claude_endpoint};
use crate::external_provider_runtime::acp_scripted_fixture::AcpFixtureScript;
use collaboration_protocol::ProviderBindingIdentity;
use serde_json::json;
use std::path::Path;
use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfile, AccountProfileId, AccountProfileStorePort, CredentialClass,
    CreditUsagePolicy, PrincipalSlotId, ProfileAdminStatus, ProfileHomeKind,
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
// Observe the SDK calls at the far side of the embedded bridge. Only session IDs and
// prompt text are recorded, never the server configuration or account environment.
fn recorded_sdk_launch(path: &Path) -> crate::ExternalProviderLaunch {
    let root = path.parent().unwrap();
    let mut launch = crate::external_provider_supervisor::claude_sdk_test::sdk_package(root).launch;
    let module = root.join("recorded-sdk.mjs");
    let recorder = r#"
import {appendFileSync} from "node:fs";
import {connect} from "node:net";
import * as sdk from "./sdk.mjs";
export * from "./sdk.mjs";
const record = (method, sessionId, prompt) => {
    appendFileSync(capture, JSON.stringify({method, params: {sessionId, prompt}}) + "\n");
};
export function forkSession(parent, options) {
    record("forkSession", parent);
    return sdk.forkSession(parent, options);
}
export function query({prompt, options}) {
    const session = options.resume ?? options.sessionId;
    record(options.resume ? "resume" : "create", session);
    async function* observe() {
        for await (const input of prompt) {
            record("prompt", session, input.message.content);
            connect(socket).on("error", () => appendFileSync(failure, "prompt signal failed")).end();
            yield input;
        }
    }
    const result = sdk.query({options, prompt: observe()});
    const close = result.close.bind(result);
    result.close = () => {
        record(options.resume ? "close" : "closeCreated", session);
        close();
    };
    return result;
}
"#;
    let config = format!(
        "const capture = {}, socket = {}, failure = {};\n",
        json!(path),
        json!(path.with_extension("sock")),
        json!(path.with_extension("error")),
    );
    std::fs::write(&module, config + recorder).unwrap();
    launch
        .environment
        .iter_mut()
        .find(|(key, _)| key == "SWITCHBOARD_CLAUDE_SDK_PATH")
        .unwrap()
        .1 = module.to_str().unwrap().to_owned();
    launch
}

fn archive_recovery_launch(path: &Path) -> crate::ExternalProviderLaunch {
    AcpFixtureScript::new()
        .expect_request("init","initialize",json!({}))
        .respond("init",json!({"protocolVersion":1,"agentCapabilities":{"loadSession":true,"mcpCapabilities":{"http":true},"sessionCapabilities":{"fork":{},"close":{},"additionalDirectories":{}}}}))
        .record_diagnostics(path.with_extension("error"))
        .launch()
}

pub(super) struct Boot<'a> {
    pub fail_fork_mint: Option<Arc<super::fork_reasons::FailForkMint>>,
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
        let managed = scenario.uses_managed_account();
        let mut launch = if managed {
            recorded_sdk_launch(self.path)
        } else if restart
            && matches!(
                scenario,
                DriverScenario::Case(Scenario::ForkFailure(
                    super::fork_reasons::Failure::NoRegistrar
                ))
            )
        {
            super::fork_reasons::unregistered_peer(self.path)
        } else if restart {
            archive_recovery_launch(self.path)
        } else {
            super::script(self.path, scenario)
        };
        let binding = if managed {
            let owner: workspace_ids::PersonId =
                "019abcde-f001-7a23-8b45-6789abcdef20".parse().unwrap();
            let pins = crate::ProviderSessionAccountPinStore::new(
                self.store.clone(),
                self.binding.endpoint.service_id.clone(),
                self.machine.clone(),
            );
            let accounts = crate::harness_accounts_composition::compose_host_accounts(
                root,
                &root.join("codex"),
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
                        credential: CredentialClass::Personal {
                            owner_person_id: owner.clone(),
                        },
                        admin_status: ProfileAdminStatus::Enabled,
                        home: ProfileHomeKind::ManagedIsolated,
                        credit_usage_policy: CreditUsagePolicy::Disallow,
                        weekly_quota_floor_bps: None,
                        created_at_ms: 1,
                        updated_at_ms: 1,
                        principal_slot_id: Some(PrincipalSlotId::new_v7(1, [7; 10])),
                    })
                    .await
                    .unwrap();
            }
            let spec = accounts
                .prepare_claude_startup_launch(&owner)
                .await
                .unwrap();
            let template = ClaudeWorkerTemplate {
                launch: launch.clone(),
                servers: vec![McpHttpServer::new("router-session", self.server.to_owned())],
                hub: self.hub.clone(),
                clock: self.clock.clone(),
                endpoint_id: "claude-local".into(),
            };
            crate::apply_claude_launch_spec(&mut launch, &spec).unwrap();
            let runtime = crate::claude_sdk_runtime::ClaudeSdkRuntime::start(
                launch,
                template.servers.clone(),
                Vec::new(),
                self.clock.clone(),
            )
            .await
            .unwrap();
            let mut binding = runtime.into_binding(self.binding.clone());
            accounts.confirm_claude_startup_door_ready(&spec).unwrap();
            binding.claude = Some(managed_claude_endpoint(&accounts, owner, &spec, template).1);
            binding
        } else {
            let endpoint = serde_json::to_value(&self.binding.endpoint)
                .and_then(serde_json::from_value)
                .unwrap();
            ExternalProviderRuntime::initialize_with_mcp_http_and_hub(
                launch,
                ProviderModelPicker::Standard,
                vec![McpHttpServer::new("router-session", self.server.to_owned())],
                self.hub.clone(),
                endpoint,
                Arc::new(super::daily_driver_fixture::CommandPeer),
                self.clock.clone(),
            )
            .await
            .unwrap()
            .into_binding(self.binding.clone())
        };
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
        if let Some(failure) = &self.fail_fork_mint {
            return Arc::new(
                ExternalProviderSupervisor::new_with_test_custody(
                    binding,
                    self.store.clone(),
                    self.hub.clone(),
                    self.clock.clone(),
                    tokens,
                    failure.clone(),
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
            let requests = super::daily_driver_fixture::frames(self.path);
            assert_eq!(requests.len(), 2);
            assert_eq!(requests[0]["method"], "create");
            assert_eq!(requests[1]["method"], "closeCreated");
            assert_eq!(
                requests[1]["params"]["sessionId"],
                json!(self.parent.session_id)
            );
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
        let target = if matches!(scenario, Scenario::ManagedFork) {
            let answer = self.send(Action::ForkSession { cut_item_id: None }).await;
            let Ending::Forked { child, .. } = answer else {
                panic!("{answer:?}")
            };
            let target = collaboration_protocol::SessionRef {
                endpoint: self.parent.endpoint.clone(),
                session_id: child.session_id.to_string().try_into().unwrap(),
            };
            assert_ne!(&target, self.parent);
            assert_eq!(
                self.store
                    .lock()
                    .await
                    .account_profile_pin(&target)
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
                    .session_capabilities(&target)
                    .await
                    .is_some()
            );
            target
        } else {
            let answer = self.send(Action::CompactSession).await;
            assert!(
                matches!(answer, Ending::CompactionStarted { .. }),
                "{answer:?}"
            );
            self.parent.clone()
        };
        tokio::select! {
            peer = socket.accept() => drop(peer.unwrap()),
            () = async {
                while !self.path.with_extension("error").exists() {
                    tokio::task::yield_now().await;
                }
            } => panic!("managed worker received an unexpected frame"),
        }
        let mut frames = super::daily_driver_fixture::frames(self.path);
        // A prior boot can close its query during teardown.
        frames.retain(|row| row["method"] != "closeCreated");
        assert_eq!(frames[0]["method"], "create");
        assert_eq!(
            frames[0]["params"]["sessionId"],
            json!(self.parent.session_id)
        );
        if matches!(scenario, Scenario::ManagedFork) {
            assert_eq!(frames[1]["method"], "forkSession");
            assert_eq!(
                frames[1]["params"]["sessionId"],
                json!(self.parent.session_id)
            );
            assert_eq!(frames[2]["method"], "resume");
            assert_eq!(frames[2]["params"]["sessionId"], json!(target.session_id));
            assert_eq!(frames[3]["method"], "prompt");
            assert_eq!(frames[3]["params"]["sessionId"], json!(target.session_id));
            assert!(!frames.iter().any(|frame| frame["method"] == "resume"
                && frame["params"]["sessionId"] == json!(self.parent.session_id)));
        } else {
            assert_eq!(frames[1]["method"], "resume");
            assert_eq!(
                frames[1]["params"]["sessionId"],
                json!(self.parent.session_id)
            );
            assert_eq!(frames[2]["method"], "prompt");
            assert_eq!(frames[2]["params"]["sessionId"], json!(target.session_id));
            assert_eq!(frames[2]["params"]["prompt"], "/compact");
        }
    }
}
