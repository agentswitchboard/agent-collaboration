//! Provider settings and Session lifecycle tools.
use super::{
    CallToolResult, CollaborationMcpServer, ConversationOperationSubmission,
    ConversationResumeRequest, McpToolOutput, OperationEffect, Parameters,
    ProviderSettingsAcceptRequest, ProviderSettingsFailure, ProviderSettingsResult,
    ProviderSettingsSetRequest, tool, tool_router, typed_failure_result,
};
use super::{
    conversation_tool_requests::{SessionControlInput, ToolTarget},
    remote_session_tools::{RemoteOrLocal, remote_result, session_caller},
};
use collaboration_protocol::remote_sessions::{RemoteControlResult, RemoteSessionAction};

#[tool_router(router = provider_control_tool_router, vis = "pub(super)")]
impl CollaborationMcpServer {
    #[tool(name = "conversation_settings_set", description = "Sets one advertised provider Session mode, model, effort, or fast value as an authorized Owner, Parent, or Delegate. A full-access mode (Claude bypassPermissions) needs the Owner, or fullAccessApprovalId naming the Mac owner's approved session_full_access request for exactly this Session and mode (raise one with `codex-router session request-full-access --elevate`); Central uses the approval once before the mode changes. An ambiguous provider response leaves settings gated.", output_schema = rmcp::handler::server::tool::schema_for_type::<McpToolOutput<ProviderSettingsResult>>())]
    pub(super) async fn conversation_settings_set(
        &self,
        Parameters(request): Parameters<ProviderSettingsSetRequest>,
        context: rmcp::service::RequestContext<rmcp::service::RoleServer>,
    ) -> CallToolResult {
        if !self
            .application
            .conversations()
            .public_session_target(&request.target)
            .await
        {
            return super::caller_auth::saved_state_refusal(
                collaboration_protocol::ConversationOperationFailureKind::NotFound,
                None,
            );
        }
        let authenticated = super::caller_auth::authenticated_caller(&context);
        if let Err(refused) = super::caller_auth::enforce_settings_caller(
            self.trust.is_owner_socket(),
            &authenticated,
            self.mcp_token_authenticator.as_deref(),
            &request.actor,
        ) {
            return *refused;
        }
        let transport = if self.trust.is_owner_socket() {
            collaboration_contracts::SettingsTransportAuthority::OwnerSocket
        } else {
            collaboration_contracts::SettingsTransportAuthority::ModelTcp
        };
        typed_failure_result::<ProviderSettingsFailure, _, _>(
            self.application
                .conversations()
                .settings_set_with_transport(request, transport)
                .await,
            OperationEffect::Unknown,
        )
    }

    #[tool(name = "conversation_settings_accept", description = "Accepts the provider Session's currently reported settings as an authorized Owner, Parent, or Delegate and clears the prompt gate without an agent RPC.", output_schema = rmcp::handler::server::tool::schema_for_type::<McpToolOutput<ProviderSettingsResult>>())]
    pub(super) async fn conversation_settings_accept(
        &self,
        Parameters(request): Parameters<ProviderSettingsAcceptRequest>,
        context: rmcp::service::RequestContext<rmcp::service::RoleServer>,
    ) -> CallToolResult {
        if !self
            .application
            .conversations()
            .public_session_target(&request.target)
            .await
        {
            return super::caller_auth::saved_state_refusal(
                collaboration_protocol::ConversationOperationFailureKind::NotFound,
                None,
            );
        }
        let authenticated = super::caller_auth::authenticated_caller(&context);
        if let Err(refused) = super::caller_auth::enforce_settings_caller(
            self.trust.is_owner_socket(),
            &authenticated,
            self.mcp_token_authenticator.as_deref(),
            &request.actor,
        ) {
            return *refused;
        }
        let transport = if self.trust.is_owner_socket() {
            collaboration_contracts::SettingsTransportAuthority::OwnerSocket
        } else {
            collaboration_contracts::SettingsTransportAuthority::ModelTcp
        };
        typed_failure_result::<ProviderSettingsFailure, _, _>(
            self.application
                .conversations()
                .settings_accept_with_transport(request, transport)
                .await,
            OperationEffect::None,
        )
    }

    #[tool(name = "conversation_resume", description = "Resumes one advertised provider Session as an inspectable operation. The agent supplies no history replay; inspect the operation ID after an uncertain response.", output_schema = rmcp::handler::server::tool::schema_for_type::<McpToolOutput<ConversationOperationSubmission>>())]
    pub(super) async fn conversation_resume(
        &self,
        Parameters(request): Parameters<ConversationResumeRequest>,
    ) -> CallToolResult {
        if !self
            .application
            .conversations()
            .public_session_target(&request.target)
            .await
        {
            return super::caller_auth::saved_state_refusal(
                collaboration_protocol::ConversationOperationFailureKind::NotFound,
                None,
            );
        }
        if let Err(kind) = self
            .application
            .conversations()
            .guard_session_work(
                &request.target,
                None,
                Some(&request.operation_id),
                collaboration_protocol::ProviderOperationKind::ConversationResume,
            )
            .await
        {
            return super::caller_auth::saved_state_refusal(kind, Some(&request.operation_id));
        }
        typed_failure_result::<collaboration_protocol::ConversationOperationFailure, _, _>(
            self.application
                .conversations()
                .conversation_resume(request)
                .await,
            OperationEffect::Unknown,
        )
    }

    #[tool(name = "conversation_close", description = "Closes a saved session until explicit Reopen. Only the local owner or the session that started it may close it. Inspect the operation ID after an uncertain response.", output_schema = rmcp::handler::server::tool::schema_for_type::<McpToolOutput<RemoteOrLocal<ConversationOperationSubmission,RemoteControlResult>>>())]
    pub(super) async fn conversation_close(
        &self,
        Parameters(request): Parameters<SessionControlInput>,
        context: rmcp::service::RequestContext<rmcp::service::RoleServer>,
    ) -> CallToolResult {
        let caller = super::caller_auth::authenticated_caller(&context);
        if let Err(refused) = super::caller_auth::enforce_session_control_caller(
            self.trust.is_owner_socket(),
            &caller,
            self.mcp_token_authenticator.as_deref(),
            &request.requested_by,
            &request.operation_id,
        ) {
            return *refused;
        }
        let target = match request.address.resolve() {
            Err(message) => return super::validation_failure(message),
            Ok(ToolTarget::Remote(target)) => {
                let Ok(verified) = session_caller(&caller) else {
                    return super::validation_failure(
                        "a remote session change requires an authenticated session",
                    );
                };
                return remote_result(
                    self.application
                        .conversations()
                        .control_remote_session(verified, target, RemoteSessionAction::Close)
                        .await,
                    None,
                );
            }
            Ok(ToolTarget::Local(target)) => target,
        };
        if !self
            .application
            .conversations()
            .public_session_target(&target)
            .await
        {
            return super::caller_auth::saved_state_refusal(
                collaboration_protocol::ConversationOperationFailureKind::NotFound,
                None,
            );
        }
        let request = collaboration_protocol::ConversationCloseRequest {
            target,
            operation_id: request.operation_id,
            generation: request.generation,
            requested_by: request.requested_by,
            approver: request.approver,
        };
        typed_failure_result::<collaboration_protocol::ConversationOperationFailure, _, _>(
            self.application
                .conversations()
                .conversation_close(request)
                .await,
            OperationEffect::Unknown,
        )
    }

    #[tool(name = "conversation_reopen", description = "Reopens a closed session without loading it. Only the local owner or the session that started it may reopen it. Archived sessions stay sealed. Inspect the operation ID after an uncertain response.", output_schema = rmcp::handler::server::tool::schema_for_type::<McpToolOutput<RemoteOrLocal<ConversationOperationSubmission,RemoteControlResult>>>())]
    pub(super) async fn conversation_reopen(
        &self,
        Parameters(request): Parameters<SessionControlInput>,
        context: rmcp::service::RequestContext<rmcp::service::RoleServer>,
    ) -> CallToolResult {
        let caller = super::caller_auth::authenticated_caller(&context);
        if let Err(refused) = super::caller_auth::enforce_session_control_caller(
            self.trust.is_owner_socket(),
            &caller,
            self.mcp_token_authenticator.as_deref(),
            &request.requested_by,
            &request.operation_id,
        ) {
            return *refused;
        }
        let target = match request.address.resolve() {
            Err(message) => return super::validation_failure(message),
            Ok(ToolTarget::Remote(target)) => {
                let Ok(verified) = session_caller(&caller) else {
                    return super::validation_failure(
                        "a remote session change requires an authenticated session",
                    );
                };
                return remote_result(
                    self.application
                        .conversations()
                        .control_remote_session(verified, target, RemoteSessionAction::Reopen)
                        .await,
                    None,
                );
            }
            Ok(ToolTarget::Local(target)) => target,
        };
        if !self
            .application
            .conversations()
            .public_session_target(&target)
            .await
        {
            return super::caller_auth::saved_state_refusal(
                collaboration_protocol::ConversationOperationFailureKind::NotFound,
                None,
            );
        }
        let request = collaboration_protocol::ConversationReopenRequest {
            target,
            operation_id: request.operation_id,
            generation: request.generation,
            requested_by: request.requested_by,
            approver: request.approver,
        };
        typed_failure_result::<collaboration_protocol::ConversationOperationFailure, _, _>(
            self.application
                .conversations()
                .conversation_reopen(request)
                .await,
            OperationEffect::Unknown,
        )
    }
}
