//! Endpoint and session tools.
use super::{
    API_RESULT_BUDGET, CallToolResult, ClientError, CollaborationMcpServer, EmptyToolInput,
    EndpointInventory, InstallationIdentity, McpToolOutput, NativeInspectParams,
    NativeInspectResult, NativeInterruptParams, NativeInterruptResult, NativeRenameParams,
    NativeRenameResult, NativeSessionListParams, NativeSessionListResult, OperationEffect,
    Parameters, ProviderInspectFailure, ProviderSessionInspectRequest,
    ProviderSessionInspectResult, ProviderSessionListParams, ProviderSessionListResult,
    application_result, failure, success_result, tool, tool_router, typed_failure_result,
};
use collaboration_protocol::{CodexAccountFolders, CodexSessionServer, CodexSessionServerRequest};

#[tool_router(router = session_tool_router, vis = "pub(super)")]
impl CollaborationMcpServer {
    #[tool(name = "installation_show", description = "Shows this Router's stable installation peer.", output_schema = rmcp::handler::server::tool::schema_for_type::<McpToolOutput<InstallationIdentity>>())]
    pub(super) async fn installation_show(
        &self,
        Parameters(EmptyToolInput {}): Parameters<EmptyToolInput>,
    ) -> CallToolResult {
        application_result(
            self.application.sessions().installation_show(),
            OperationEffect::None,
        )
    }

    /// The owner's own list of stored sessions reads the accounts' folders itself. It gets
    /// their labels too, so this is answered on the owner's own socket alone.
    #[tool(name = "codex_account_folders", description = "Names the folders of this Mac's managed Codex accounts. For the clients of this Mac, on the owner socket.", output_schema = rmcp::handler::server::tool::schema_for_type::<McpToolOutput<CodexAccountFolders>>())]
    pub(super) async fn codex_account_folders(
        &self,
        Parameters(EmptyToolInput {}): Parameters<EmptyToolInput>,
    ) -> CallToolResult {
        if !self.trust.is_owner_socket() {
            return super::validation_failure("this call is answered on the owner socket only");
        }
        success_result(&self.application.sessions().codex_account_folders().await)
    }

    /// The clients of this Mac ask this before they talk to Codex themselves. It names
    /// sockets of the owner's accounts, so it is answered on the owner's own socket alone,
    /// and no agent sees it among its tools.
    #[tool(name = "codex_session_server", description = "Names the Codex server on this Mac that has a session. For the clients of this Mac, on the owner socket.", output_schema = rmcp::handler::server::tool::schema_for_type::<McpToolOutput<CodexSessionServer>>())]
    pub(super) async fn codex_session_server(
        &self,
        Parameters(request): Parameters<CodexSessionServerRequest>,
    ) -> CallToolResult {
        if !self.trust.is_owner_socket() {
            return super::validation_failure("this call is answered on the owner socket only");
        }
        success_result(
            &self
                .application
                .sessions()
                .codex_session_server(request)
                .await,
        )
    }

    #[tool(name = "endpoints_list", description = "Lists collaboration endpoints. Read-only; successful discovery is not evidence that an agent assignment completed.", output_schema = rmcp::handler::server::tool::schema_for_type::<McpToolOutput<EndpointInventory>>())]
    pub(super) async fn endpoints_list(
        &self,
        Parameters(EmptyToolInput {}): Parameters<EmptyToolInput>,
    ) -> CallToolResult {
        application_result(
            self.application.sessions().endpoints_list(),
            OperationEffect::None,
        )
    }

    #[tool(name = "sessions_list", description = "Lists stored, loaded, or active Codex conversations using the selected scope. Claude Code sessions use provider_sessions_list. Read-only and never resumes a conversation.", output_schema = rmcp::handler::server::tool::schema_for_type::<McpToolOutput<NativeSessionListResult>>())]
    pub(super) async fn sessions_list(
        &self,
        Parameters(request): Parameters<NativeSessionListParams>,
    ) -> CallToolResult {
        if String::from(request.endpoint.endpoint_id.clone()) == "claude-local" {
            return failure(
                ClientError::Rejected {
                    code: -32050,
                    data: Some(serde_json::json!({
                        "kind": "unsupportedCapability",
                        "stage": "discovery",
                        "message": "Use provider_sessions_list for Claude Code sessions"
                    })),
                },
                OperationEffect::None,
            );
        }
        application_result(
            self.application
                .sessions()
                .codex_session_list(request, API_RESULT_BUDGET)
                .await,
            OperationEffect::None,
        )
    }

    #[tool(name = "provider_sessions_list", description = "Lists Router-hosted provider Sessions and native Claude Code observations. Stored/all reads managed Sessions; stored/interactive on canonical Claude reads native background history. Loaded/interactive includes live peers and known nonterminal jobs; native active requires working or busy evidence. Native coverage reports independent peer/background completeness. Pages are not snapshots, so sessions may move between pages.", output_schema = rmcp::handler::server::tool::schema_for_type::<McpToolOutput<ProviderSessionListResult>>())]
    pub(super) async fn provider_sessions_list(
        &self,
        Parameters(request): Parameters<ProviderSessionListParams>,
    ) -> CallToolResult {
        application_result(
            self.application
                .sessions()
                .provider_session_list(request, API_RESULT_BUDGET)
                .await,
            OperationEffect::None,
        )
    }

    #[tool(name = "provider_session_inspect", description = "Inspects one Router-owned provider Session, including live state, capability report, authentication status, and last advertised settings options.", output_schema = rmcp::handler::server::tool::schema_for_type::<McpToolOutput<ProviderSessionInspectResult>>())]
    pub(super) async fn provider_session_inspect(
        &self,
        Parameters(request): Parameters<ProviderSessionInspectRequest>,
    ) -> CallToolResult {
        typed_failure_result::<ProviderInspectFailure, _, _>(
            self.application
                .conversations()
                .provider_session_inspect(request)
                .await,
            OperationEffect::None,
        )
    }

    #[tool(name = "session_inspect", description = "Inspects one exact conversation target without changing its identity. Attachment or backend failures retain structured target/effect evidence.", output_schema = rmcp::handler::server::tool::schema_for_type::<McpToolOutput<NativeInspectResult>>())]
    pub(super) async fn session_inspect(
        &self,
        Parameters(request): Parameters<NativeInspectParams>,
    ) -> CallToolResult {
        application_result(
            self.application
                .sessions()
                .codex_session_inspect(request, API_RESULT_BUDGET)
                .await,
            OperationEffect::None,
        )
    }

    #[tool(name = "session_rename", description = "Renames one exact conversation. Dispatches once and never automatically replays an uncertain mutation.", output_schema = rmcp::handler::server::tool::schema_for_type::<McpToolOutput<NativeRenameResult>>())]
    pub(super) async fn session_rename(
        &self,
        Parameters(request): Parameters<NativeRenameParams>,
    ) -> CallToolResult {
        application_result(
            self.application
                .sessions()
                .codex_session_rename(request)
                .await,
            OperationEffect::Unknown,
        )
    }

    #[tool(name = "turn_interrupt", description = "Interrupts only the supplied exact turn with its generation guard. A receipt does not assert assignment success or observed cessation.", output_schema = rmcp::handler::server::tool::schema_for_type::<McpToolOutput<NativeInterruptResult>>())]
    pub(super) async fn turn_interrupt(
        &self,
        Parameters(request): Parameters<NativeInterruptParams>,
    ) -> CallToolResult {
        application_result(
            self.application
                .sessions()
                .codex_turn_interrupt(request, API_RESULT_BUDGET)
                .await,
            OperationEffect::Unknown,
        )
    }
}
