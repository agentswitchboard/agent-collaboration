//! Shared ACP startup and archive recovery for the daily command scenarios.
use super::{
    Arc, DriverScenario, ExternalProviderRuntime, ExternalProviderSupervisor, ManualClock,
    McpHttpServer, Mutex, ProviderModelPicker, ProviderOperationStore, Scenario,
    SessionMcpTokenRegistry,
};
use crate::external_provider_runtime::acp_scripted_fixture::AcpFixtureScript;
use collaboration_protocol::ProviderBindingIdentity;
use serde_json::json;
use std::path::Path;
use switchboard_session_events::ProviderSessionEventHub;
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
        let launch = if restart
            && matches!(
                scenario,
                DriverScenario::Case(Scenario::ForkFailure(
                    super::fork_reasons::Failure::NoRegistrar
                ))
            ) {
            super::fork_reasons::unregistered_peer(self.path)
        } else if restart {
            archive_recovery_launch(self.path)
        } else {
            super::script(self.path, scenario)
        };
        let binding = {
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
