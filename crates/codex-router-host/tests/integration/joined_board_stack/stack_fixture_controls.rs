//! Central lifecycle controls and raw HTTP workspace call helper for `JoinedBoardStack`.

use std::sync::Arc;

use collaboration_client::central_tool_port::{WorkspaceAnswer, WorkspaceOperation};
use runtime_primitives::SyncTime;
use switchboard_message_custody::outbox_dispatch::FlushReport;
use switchboard_message_system::CloseReport;
use workspace_ids::RequestId;

use super::{FLUSH_MARKS_BEFORE_GIVING_UP, JoinedBoardStack, apply_through_port};

impl JoinedBoardStack {
    /// One raw MCP `tools/call` over HTTP to `/mcp/workspace` on a loopback listener serving
    /// the same application; answers the JSON-RPC response.
    pub(in super::super) async fn raw_workspace_call(
        &self,
        tool: &str,
        arguments: serde_json::Value,
    ) -> serde_json::Value {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let shutdown = tokio_util::sync::CancellationToken::new();
        let config = collaboration_mcp::CollaborationApiConfig {
            application: self.application.clone(),
            service_directory: self.directory.path().to_owned(),
            native_definitions: None,
            router_executable_check: Arc::new(collaboration_mcp::FixedRouterExecutableRelation(
                collaboration_protocol::RouterExecutableRelation::Match,
            )),
            mcp_token_authenticator: None,
            session_read: None,
            concurrent_requests: collaboration_mcp::DEFAULT_CONCURRENT_REQUESTS,
            shutdown: shutdown.clone(),
        };
        let api = collaboration_mcp::collaboration_api_router(
            &config,
            collaboration_mcp::CollaborationApiListener::LoopbackTcp {
                allow_switchboard_ticket: true,
                address,
                proxy_authority: None,
            },
        );
        let serving = tokio::spawn(collaboration_mcp::serve_collaboration_api(
            listener,
            api,
            shutdown.clone(),
        ));
        let response = reqwest::Client::new()
            .post(format!(
                "http://{address}{}",
                collaboration_protocol::WORKSPACE_MCP_PATH
            ))
            .header("Content-Type", "application/json")
            .header("Accept", "application/json, text/event-stream")
            .header("MCP-Protocol-Version", "2025-11-25")
            .json(
                &serde_json::json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
                "params":{"name":tool,"arguments":arguments}}),
            )
            .send()
            .await
            .unwrap();
        let answer = response.json().await.unwrap();
        shutdown.cancel();
        serving.await.unwrap().unwrap();
        answer
    }

    /// Flushes at `mark`, then at each later minute mark, until custody's flush answers a
    /// write. A flush made while the link is still redialling answers nothing and keeps the
    /// write for the next mark.
    pub(in super::super) async fn flush_until_answered(&mut self, mark: SyncTime) -> FlushReport {
        let mut mark = mark;
        for _ in 0..FLUSH_MARKS_BEFORE_GIVING_UP {
            let report = self.flush_at(mark).await;
            if !report.answered.is_empty() {
                return report;
            }
            mark = mark.after(std::time::Duration::from_secs(60));
        }
        panic!("no flush answered a write within {FLUSH_MARKS_BEFORE_GIVING_UP} marks");
    }

    /// Applies `operation` in the board's workspace as its author, through the Central port,
    /// for setup no tool performs.
    pub(in super::super) async fn apply_in_workspace(
        &self,
        request_id: RequestId,
        operation: WorkspaceOperation,
    ) -> WorkspaceAnswer {
        apply_through_port(
            &self.mac.front,
            &self.author,
            request_id,
            Some(self.workspace.clone()),
            operation,
        )
        .await
    }

    /// Interrupts Central's machine link, as an outage would: the Mac's socket closes and its
    /// dials are refused, while Central keeps its stores.
    pub(in super::super) async fn interrupt_central(&mut self) {
        let Some(central) = self.central.as_mut() else {
            panic!("Central was stopped");
        };
        central.interrupt_link().await.unwrap();
    }

    /// Serves Central's machine link again at its address, over the same stores; the Mac
    /// redials on its own once its clock reaches the retry.
    pub(in super::super) async fn resume_central(&mut self) {
        let Some(central) = self.central.as_mut() else {
            panic!("Central was stopped");
        };
        central.resume_link().await.unwrap();
    }

    /// Restarts Central from its stores on disk: the host and every store close, and a new host
    /// opens over the same SQLite files at the same address. The Mac redials on its own once its
    /// clock reaches the retry.
    pub(in super::super) async fn restart_central(&mut self) {
        let Some(central) = self.central.as_mut() else {
            panic!("Central was stopped");
        };
        central.restart_host().await.unwrap();
    }

    /// Closes Central, so the Mac's link can no longer reach it.
    pub(in super::super) async fn stop_central(&mut self) {
        if let Some(central) = self.central.take() {
            central.close().await.unwrap();
        }
    }

    pub(in super::super) async fn close(mut self) {
        let central = self.central.take();
        self.api.stop().await.unwrap();
        assert_eq!(self.mac.system.close().await, CloseReport::Closed);
        if let Some(central) = central {
            central.close().await.unwrap();
        }
    }
}
