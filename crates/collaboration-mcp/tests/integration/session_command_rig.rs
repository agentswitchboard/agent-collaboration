//! A real loopback `/mcp/session` listener serving the session command tools beside the read
//! tools, built only from the package's public API: a real ticket authority feed and gate, real
//! local owner proofs, a real token registry for agents' `Bearer` sessions, one session's real
//! log, and the Router's real command owner over it (`command_owner_fixture`).

use std::future::Future;
use std::io;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;

use collaboration_mcp::{
    CollaborationApiConfig, CollaborationApiListener, DEFAULT_CONCURRENT_REQUESTS,
    FixedRouterExecutableRelation, ReadConnectionPool, ReaderPoolLimits, SavedLoad,
    SavedSessionLoads, SessionReadAdmission, SessionReadServing, collaboration_api_router,
    serve_collaboration_api,
};
use collaboration_protocol::{McpEndpoint, ProviderIdentity, RouterExecutableRelation};
use collaboration_service::{ApplicationFixture, SessionMcpTokenRegistry};
use reqwest::header::{ACCEPT, CONTENT_TYPE};
use serde_json::{Value, json};
use switchboard_session_read_service::ReadLimits;
use switchboard_session_read_service::test_support::OneSessionReader;
use switchboard_ticket_authority::LocalOwnerProofAuthority;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::command_owner_fixture::{CentralTitles, command_owner};
use crate::read_ticket_fixture::{MACHINE, NOW_MS, OWNER, ReadTicketFixture, workspace};

const SERVICE_ID: &str = "00000000-0000-4000-8000-000000000001";
const SERVICE_EPOCH: &str = "00000000-0000-4000-8000-000000000002";
const PROTOCOL_VERSION: &str = "2025-11-25";

/// No saved session to load: the command tools never load one.
struct NoSavedLoads;

impl SavedSessionLoads for NoSavedLoads {
    fn saved_load<'call>(
        &'call self,
        _session_id: &'call workspace_ids::SessionId,
    ) -> Pin<Box<dyn Future<Output = Option<SavedLoad>> + Send + 'call>> {
        Box::pin(async { None })
    }
}

/// One listener, its session and the stand-ins the command owner talks to.
pub(crate) struct CommandRig {
    pub(crate) commands: switchboard_session_command_service::SessionCommandService,
    pub(crate) feed: ReadTicketFixture,
    pub(crate) session: OneSessionReader,
    pub(crate) central: Arc<CentralTitles>,
    pub(crate) agent_tokens: Arc<SessionMcpTokenRegistry>,
    proofs: LocalOwnerProofAuthority,
    base_url: String,
    http: reqwest::Client,
    shutdown: CancellationToken,
    _served: JoinHandle<io::Result<()>>,
    directory: tempfile::TempDir,
}

impl CommandRig {
    /// A listener over `feed` whose one session is bound to workspace `bound_to`, or to none,
    /// which only the local owner reaches.
    pub(crate) async fn open(feed: ReadTicketFixture, bound_to: Option<u16>) -> Self {
        Self::open_with_saved_agent(feed, bound_to, None).await
    }

    pub(crate) async fn open_with_saved_agent(
        feed: ReadTicketFixture,
        bound_to: Option<u16>,
        saved: Option<switchboard_session_calls::session_client::AgentProgram>,
    ) -> Self {
        Self::with_saved_state(feed, bound_to, saved, None).await
    }
    pub(crate) async fn with_saved_state(
        feed: ReadTicketFixture,
        bound_to: Option<u16>,
        saved: Option<switchboard_session_calls::session_client::AgentProgram>,
        refusal: Option<switchboard_session_payloads::CommandRefusalCode>,
    ) -> Self {
        Self::configured(feed, bound_to, saved, refusal, None).await
    }

    pub(crate) async fn configured(
        feed: ReadTicketFixture,
        bound_to: Option<u16>,
        saved: Option<switchboard_session_calls::session_client::AgentProgram>,
        refusal: Option<switchboard_session_payloads::CommandRefusalCode>,
        accounts: Option<switchboard_session_command_service::AccountSwitchRuntime>,
    ) -> Self {
        Self::build(feed, bound_to, saved, refusal, accounts, None).await
    }

    pub(crate) async fn with_restore(
        feed: ReadTicketFixture,
        bound_to: Option<u16>,
        saved: Option<switchboard_session_calls::session_client::AgentProgram>,
        refusal: Option<switchboard_session_payloads::CommandRefusalCode>,
        restore_error: Option<switchboard_session_command_service::RestoreOutcome>,
    ) -> Self {
        Self::build(feed, bound_to, saved, refusal, None, restore_error).await
    }

    async fn build(
        feed: ReadTicketFixture,
        bound_to: Option<u16>,
        saved: Option<switchboard_session_calls::session_client::AgentProgram>,
        refusal: Option<switchboard_session_payloads::CommandRefusalCode>,
        accounts: Option<switchboard_session_command_service::AccountSwitchRuntime>,
        restore_error: Option<switchboard_session_command_service::RestoreOutcome>,
    ) -> Self {
        switchboard_outbound_tls::install_post_quantum_tls_provider().expect("TLS provider");
        let directory = tempfile::tempdir().expect("tempdir");
        let bound_to = bound_to.map(|index| workspace(index).parse().expect("workspace"));
        let key = if accounts.is_some() {
            switchboard_session_events::SessionLogKey::for_hub_session(
                SERVICE_ID,
                "claude-local",
                "in-workspace",
            )
        } else {
            switchboard_session_events::SessionLogKey::new("service/endpoint/in-workspace")
        };
        let session = OneSessionReader::open_for_log_key(
            directory.path(),
            MACHINE.parse().expect("machine"),
            bound_to.as_ref(),
            Arc::clone(feed.gate.gate()),
            feed.clock.clone(),
            ReadLimits::default(),
            key,
        )
        .await
        .expect("session log");
        let central = Arc::new(CentralTitles::default());
        let agent_tokens = Arc::new(SessionMcpTokenRegistry::new());
        let proofs = LocalOwnerProofAuthority::new(501).expect("proof key");
        let limits = ReadLimits::default();
        let shutdown = CancellationToken::new();
        let commands = match saved {
            None => command_owner(&session, &feed, Arc::clone(&central)),
            Some(program) => crate::command_owner_fixture::command_owner_for(
                &session,
                &feed,
                Arc::clone(&central),
                program,
                false,
                restore_error,
                refusal,
            ),
        };
        if let Some(accounts) = accounts {
            accounts.install(&commands);
        }
        let config = CollaborationApiConfig {
            application: ApplicationFixture::new(SERVICE_ID, SERVICE_EPOCH)
                .expect("service identity")
                .build(),
            service_directory: directory.path().to_owned(),
            native_definitions: None,
            router_executable_check: Arc::new(FixedRouterExecutableRelation(
                RouterExecutableRelation::Match,
            )),
            mcp_token_authenticator: Some(Arc::clone(&agent_tokens) as _),
            session_read: Some(SessionReadServing {
                admission: SessionReadAdmission::new(
                    Arc::clone(&feed.gate),
                    ReadTicketFixture::binding(),
                    proofs.verifier(),
                    MACHINE.parse().expect("machine"),
                    feed.clock.clone(),
                ),
                readers: Arc::new(ReadConnectionPool::new(
                    session.service(),
                    MACHINE.parse().expect("machine"),
                    feed.clock.clone(),
                    ReaderPoolLimits {
                        idle_after: limits.pin_lifetime,
                        readers: limits.pins_total,
                    },
                )),
                loads: Arc::new(NoSavedLoads),
                local_owner: ProviderIdentity::try_human("fixture-owner".to_owned())
                    .expect("owner identity"),
                commands: Some(commands.clone()),
            }),
            concurrent_requests: DEFAULT_CONCURRENT_REQUESTS,
            shutdown: shutdown.clone(),
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind loopback TCP");
        let address = listener.local_addr().expect("loopback address");
        let api = collaboration_api_router(
            &config,
            CollaborationApiListener::LoopbackTcp {
                allow_switchboard_ticket: true,
                address,
            },
        );
        let served = tokio::spawn(serve_collaboration_api(listener, api, shutdown.clone()));
        Self {
            commands,
            feed,
            session,
            central,
            agent_tokens,
            proofs,
            base_url: format!("http://{address}"),
            http: reqwest::Client::new(),
            shutdown,
            _served: served,
            directory,
        }
    }

    /// A local owner proof for the Mac's owner, under the key the listener checks.
    pub(crate) fn owner_proof(&self) -> String {
        self.proofs
            .issuer()
            .issue(
                &MACHINE.parse().expect("machine"),
                &OWNER.parse().expect("owner"),
                NOW_MS,
            )
            .expect("proof")
    }

    /// The session log's SQLite file, for a case that reads or breaks the store directly.
    pub(crate) fn log_path(&self) -> PathBuf {
        self.directory.path().join("session-log.sqlite")
    }

    pub(crate) fn url(&self, endpoint: McpEndpoint) -> String {
        format!("{}{}", self.base_url, endpoint.path())
    }

    /// One JSON-RPC POST to `endpoint` with the normal MCP headers and `headers`.
    pub(crate) fn post(
        &self,
        endpoint: McpEndpoint,
        message: &Value,
        headers: &[(&str, String)],
    ) -> reqwest::RequestBuilder {
        let mut request = self
            .http
            .post(self.url(endpoint))
            .header(CONTENT_TYPE, "application/json")
            .header(ACCEPT, "application/json, text/event-stream")
            .header("mcp-protocol-version", PROTOCOL_VERSION)
            .body(message.to_string());
        for (name, value) in headers {
            request = request.header(*name, value);
        }
        request
    }

    /// The `tools/call` request for `tool` on `/mcp/session`.
    pub(crate) fn tool_request(
        &self,
        tool: &str,
        arguments: &Value,
        headers: &[(&str, String)],
    ) -> reqwest::RequestBuilder {
        let message = json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "tools/call",
            "params": { "name": tool, "arguments": arguments },
        });
        self.post(McpEndpoint::Session, &message, headers)
    }

    /// Status, content type and the tool result's structured content of one call.
    pub(crate) async fn call(
        &self,
        tool: &str,
        arguments: &Value,
        headers: &[(&str, String)],
    ) -> (u16, String, Value) {
        answer(self.tool_request(tool, arguments, headers).send().await).await
    }

    /// The tools `endpoint` lists.
    pub(crate) async fn listed_tools(&self, endpoint: McpEndpoint) -> Vec<Value> {
        let list = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"});
        let message: Value = self
            .post(endpoint, &list, &[])
            .send()
            .await
            .expect("tools/list")
            .json()
            .await
            .expect("JSON-RPC");
        message["result"]["tools"]
            .as_array()
            .cloned()
            .expect("listed tools")
    }
}

impl Drop for CommandRig {
    fn drop(&mut self) {
        self.shutdown.cancel();
    }
}

/// Status, content type and the tool result's structured content of one sent call.
pub(crate) async fn answer(sent: reqwest::Result<reqwest::Response>) -> (u16, String, Value) {
    let response = sent.expect("POST");
    let status = response.status().as_u16();
    let content_type = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    let body = response.text().await.expect("body");
    let message: Value =
        serde_json::from_str(&body).unwrap_or_else(|_| panic!("not a JSON-RPC message: {body}"));
    (
        status,
        content_type,
        message["result"]["structuredContent"].clone(),
    )
}
