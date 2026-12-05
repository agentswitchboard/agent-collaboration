//! What a joined case does to one Mac after it started: compose the interactive-session
//! parts a restarted Host would compose again, serve its MCP endpoints over another Hop 1
//! registry, and change `credentials.sqlite` rows the way damage or an earlier enrollment
//! would leave them.
#![expect(
    clippy::unwrap_used,
    reason = "Joined E2E fixture fails immediately on broken setup preconditions."
)]

use std::sync::{Arc, OnceLock};

use codex_router_host::HostInteractiveSessionBearers;
use collaboration_mcp::{
    CollaborationApiConfig, CollaborationApiListener, DEFAULT_CONCURRENT_REQUESTS,
    FixedRouterExecutableRelation, collaboration_api_router, serve_collaboration_api,
};
use collaboration_protocol::RouterExecutableRelation;
use collaboration_service::SessionMcpTokenRegistry;
use serde_json::{Value, json};
use sqlx::Connection as _;
use switchboard_session_registration::{
    InteractiveSessionAdmissionService, InteractiveSessionCredentials,
};
use tokio_util::sync::CancellationToken;

use super::MacNode;

impl MacNode {
    /// A fresh interactive-credentials view over this Mac's own stores, as a restarted Host
    /// composes it: no interactive proof answers until a reload opens it.
    pub(in super::super) fn restarted_credentials(
        &self,
    ) -> Arc<OnceLock<InteractiveSessionCredentials>> {
        let slot = Arc::new(OnceLock::new());
        let _installed = slot.set(InteractiveSessionCredentials::new(
            self.mac.system.central_calls(),
            self.custody.clone(),
            self.credentials.clone(),
            Some(self.store.clone()),
            self.clock.clone(),
        ));
        slot
    }

    /// The admission service a restarted Host composes over `credentials` and `tokens`.
    pub(in super::super) fn restarted_admission(
        &self,
        credentials: Arc<OnceLock<InteractiveSessionCredentials>>,
        tokens: Arc<SessionMcpTokenRegistry>,
    ) -> InteractiveSessionAdmissionService {
        InteractiveSessionAdmissionService::new(
            credentials,
            Arc::new(HostInteractiveSessionBearers::new(
                tokens,
                self.router_root.clone(),
            )),
            self.endpoint.service_id.clone(),
            CancellationToken::new(),
        )
    }

    /// An admission service on this Mac's live registry and credentials that writes token
    /// files beside [`MacNode::service_directory`], where the CLI run against that
    /// directory looks for its caller's token: `<router_root>/mcp-tokens/`.
    pub(in super::super) fn admission_beside_service_directory(
        &self,
    ) -> InteractiveSessionAdmissionService {
        InteractiveSessionAdmissionService::new(
            self.interactive_sessions.clone(),
            Arc::new(HostInteractiveSessionBearers::new(
                self.mcp_tokens.clone(),
                self.service_directory.parent().unwrap().to_owned(),
            )),
            self.endpoint.service_id.clone(),
            CancellationToken::new(),
        )
    }

    /// One MCP `tools/call` over HTTP to `path` on a loopback listener serving this Mac's
    /// application with `tokens` as its Hop 1 authenticator; answers the JSON-RPC response.
    pub(in super::super) async fn mcp_call_with_tokens(
        &self,
        tokens: Arc<SessionMcpTokenRegistry>,
        path: &str,
        bearer: Option<&str>,
        tool: &str,
        arguments: Value,
    ) -> Value {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let shutdown = CancellationToken::new();
        let config = CollaborationApiConfig {
            application: self.application.clone(),
            service_directory: self.root.path().to_owned(),
            native_definitions: None,
            router_executable_check: Arc::new(FixedRouterExecutableRelation(
                RouterExecutableRelation::Match,
            )),
            mcp_token_authenticator: Some(tokens),
            concurrent_requests: DEFAULT_CONCURRENT_REQUESTS,
            shutdown: shutdown.clone(),
        };
        let api = collaboration_api_router(
            &config,
            CollaborationApiListener::LoopbackTcp {
                address,
                proxy_authority: None,
            },
        );
        let serving = tokio::spawn(serve_collaboration_api(listener, api, shutdown.clone()));
        let mut request = reqwest::Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .post(format!("http://{address}{path}"))
            .header("Content-Type", "application/json")
            .header("Accept", "application/json, text/event-stream")
            .header("MCP-Protocol-Version", "2025-11-25");
        if let Some(bearer) = bearer {
            request = request.bearer_auth(bearer);
        }
        let answer: Value = request
            .json(&json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
                "params":{"name":tool,"arguments":arguments}}))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        shutdown.cancel();
        serving.await.unwrap().unwrap();
        answer
    }

    /// Runs one statement against this Mac's `credentials.sqlite` beside the store, as
    /// damage or an earlier enrollment would leave a row.
    pub(in super::super) async fn alter_credentials(&self, sql: &'static str, args: [&str; 2]) {
        let url = format!(
            "sqlite://{}",
            self.router_root.join("credentials.sqlite").display()
        );
        let mut connection = sqlx::SqliteConnection::connect(&url).await.unwrap();
        let changed = sqlx::query(sql)
            .bind(args[0])
            .bind(args[1])
            .execute(&mut connection)
            .await
            .unwrap()
            .rows_affected();
        assert_eq!(changed, 1, "{sql}");
        connection.close().await.unwrap();
    }
}
