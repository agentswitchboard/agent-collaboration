//! What a joined case does to one Mac after it started: compose the interactive-session
//! parts a restarted Host would compose again, serve its MCP endpoints over another Hop 1
//! registry, and change `credentials.sqlite` rows the way damage or an earlier enrollment
//! would leave them. And what a case seeds in Central's directory: workspaces, machine
//! allowances and collaborations.
#![expect(
    clippy::unwrap_used,
    reason = "Joined E2E fixture fails immediately on broken setup preconditions."
)]

use std::sync::{Arc, OnceLock};

use central_storage::{AlarmUpdate, GuardedStatement, RowExpectation, SqlValue, Statement};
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
use workspace_ids::{MachineId, WorkspaceId};

use super::{MacNode, TwoMacRemoteCreateStack};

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
            connectors: None,
            session_read: None,
            concurrent_requests: DEFAULT_CONCURRENT_REQUESTS,
            shutdown: shutdown.clone(),
        };
        let api = collaboration_api_router(
            &config,
            CollaborationApiListener::LoopbackTcp {
                allow_switchboard_ticket: true,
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

impl TwoMacRemoteCreateStack {
    async fn exec_central_sql(&self, sql: &'static str, args: Vec<SqlValue>) {
        let runtime = self
            .central
            .host
            .central(&self.central.organization_id)
            .await
            .unwrap();
        let outcome = runtime
            .runtime()
            .statement_host()
            .run_batch(central_storage::StatementBatch {
                statements: vec![GuardedStatement {
                    statement: Statement { sql, args },
                    expect: RowExpectation::Exactly(1),
                }],
                alarm: AlarmUpdate::Unchanged,
            })
            .await
            .unwrap();
        assert!(
            matches!(outcome, central_storage::BatchOutcome::Applied { .. }),
            "expected Applied batch outcome, got {outcome:?}"
        );
    }

    pub(in super::super) async fn seed_workspace(
        &self,
        workspace_id: &WorkspaceId,
        allow_machine: Option<&MachineId>,
    ) {
        let now = "2026-11-22T10:00:00.000Z";
        self.exec_central_sql(
            "INSERT INTO directory_workspaces (workspace_id,name,state,created_at,updated_at) VALUES (?,?,?,?,?)",
            vec![
                SqlValue::Text(workspace_id.to_string()),
                SqlValue::Text(format!("Workspace {workspace_id}")),
                SqlValue::Text("active".to_owned()),
                SqlValue::Text(now.to_owned()),
                SqlValue::Text(now.to_owned()),
            ],
        )
        .await;
        // The Owner has joined every seeded workspace (`JoinWorkspaceAsOwner`), so a case
        // varies only the machine's allowance (DEL-04 checks membership first).
        self.exec_central_sql(
            "INSERT INTO workspace_members (membership_id,workspace_id,person_id,role,state,membership_generation,added_via,added_by_person_id,removed_at,removed_by_person_id,created_at,updated_at) VALUES ('019f0000-0000-7000-8000-'||substr(?1,25,12),?1,?2,'workspace_manager','active',1,'owner_self_join',?2,NULL,NULL,?3,?3)",
            vec![
                SqlValue::Text(workspace_id.to_string()),
                SqlValue::Text(collaboration_central_conformance::signin_fixtures::OWNER.to_owned()),
                SqlValue::Text(now.to_owned()),
            ],
        )
        .await;
        if let Some(machine_id) = allow_machine {
            self.exec_central_sql(
                "INSERT INTO login_machine_allowances (allowance_id,machine_id,workspace_id,state,change_request_id,change_origin,created_at,updated_at) VALUES (substr(?1,25,8)||'-'||substr(?1,33,4)||'-7000-8000-'||substr(?2,25,12),?1,?2,'active','fixture','person',?3,?3)",
                vec![
                    SqlValue::Text(machine_id.to_string()),
                    SqlValue::Text(workspace_id.to_string()),
                    SqlValue::Text(now.to_owned()),
                ],
            )
            .await;
        }
    }

    pub(in super::super) async fn seed_collaboration(
        &self,
        ws_a: &WorkspaceId,
        ws_b: &WorkspaceId,
    ) {
        let (low, high) = if ws_a.as_str() < ws_b.as_str() {
            (ws_a.as_str(), ws_b.as_str())
        } else {
            (ws_b.as_str(), ws_a.as_str())
        };
        let now = "2026-11-22T10:00:00.000Z";
        self.exec_central_sql(
            "INSERT INTO workspace_collaborations (collaboration_id,workspace_a_id,workspace_b_id,state,created_at,updated_at) VALUES (?,?,?,'active',?,?)",
            vec![
                SqlValue::Text("019f0000-0000-7000-8000-00000000cc01".to_owned()),
                SqlValue::Text(low.to_owned()),
                SqlValue::Text(high.to_owned()),
                SqlValue::Text(now.to_owned()),
                SqlValue::Text(now.to_owned()),
            ],
        )
        .await;
    }
}
