//! Translate verified remote starts to the same Central request for either create tool.
use super::{
    CallToolResult, CollaborationMcpServer, ConversationClientError, ConversationCreateToolRequest,
    Duration, OperationEffect, conversation_call_cancelled, conversation_create_tool_result,
    failure, remote_session_tools::FollowUp,
};
impl CollaborationMcpServer {
    pub(super) async fn conversation_create_remote(
        &self,
        request: ConversationCreateToolRequest,
        creator: Option<collaboration_contracts::AuthenticatedSessionCreator>,
        context: rmcp::service::RequestContext<rmcp::service::RoleServer>,
        follow: Option<FollowUp>,
    ) -> CallToolResult {
        use collaboration_client::ConversationActor;
        use collaboration_protocol::{
            ConversationCreateRequest, ProviderIdentity, ProviderRequestedPolicy,
            ProviderRequestedSettings, ProviderWorkingDirectory,
        };
        use collaboration_service::collaboration_rejection::CollaborationRejection as _;

        let operation_id = request.create.operation_id.clone();
        let Some(creator) = creator else {
            return super::structured_tool_error(serde_json::json!({
                "kind": "authenticationRequired",
                "stage": "validation",
                "effect": "none",
                "message": "cross-Mac conversation creation requires an authenticated Hop 1 MCP session",
                "operationId": operation_id,
            }));
        };
        if request.create.fork.is_some() || request.create.root_message_id.is_some() {
            return conversation_create_tool_result(
                Err(ConversationClientError::InvalidInput(
                    "fork and rootMessageId are not supported for remote provider session creation",
                )),
                operation_id,
            );
        }
        let working_directory = match request
            .create
            .working_directory
            .to_str()
            .map(str::to_owned)
            .and_then(|path| ProviderWorkingDirectory::try_from(path).ok())
        {
            Some(path) => path,
            None => {
                return conversation_create_tool_result(
                    Err(ConversationClientError::InvalidInput(
                        "working directory must be an absolute UTF-8 path",
                    )),
                    operation_id,
                );
            }
        };
        let work_roots = match request
            .create
            .work_roots
            .iter()
            .map(|root| {
                root.to_str()
                    .map(str::to_owned)
                    .and_then(|path| ProviderWorkingDirectory::try_from(path).ok())
                    .ok_or(ConversationClientError::InvalidInput(
                        "a work root must be an absolute UTF-8 path",
                    ))
            })
            .collect::<Result<Vec<_>, _>>()
        {
            Ok(roots) => roots,
            Err(error) => return conversation_create_tool_result(Err(error), operation_id),
        };
        let to_provider_identity = |actor: &ConversationActor| match actor {
            ConversationActor::Session(session) => Ok(ProviderIdentity::Session(session.clone())),
            ConversationActor::Typed(identity) => ProviderIdentity::from_board_identity(identity)
                .map_err(ConversationClientError::InvalidInput),
        };
        let created_by = match to_provider_identity(&request.create.created_by) {
            Ok(identity) => identity,
            Err(error) => return conversation_create_tool_result(Err(error), operation_id),
        };
        let approver = match to_provider_identity(
            request
                .create
                .approver
                .as_ref()
                .unwrap_or(&request.create.created_by),
        ) {
            Ok(identity) => identity,
            Err(error) => return conversation_create_tool_result(Err(error), operation_id),
        };
        let settings = if request.create.mode.is_some()
            || request.create.model.is_some()
            || request.create.effort.is_some()
            || request.create.fast.is_some()
        {
            Some(ProviderRequestedSettings {
                mode: request.create.mode,
                model: request.create.model,
                effort: request.create.effort,
                fast: request.create.fast,
            })
        } else {
            None
        };
        let provider_request = ConversationCreateRequest {
            session_kind: request.create.session_kind,
            operation_id: operation_id.clone(),
            endpoint: request.create.endpoint,
            generation: request.create.generation,
            working_directory,
            created_by,
            approver,
            requested_policy: ProviderRequestedPolicy {
                access: request.create.access,
            },
            settings,
            work_roots,
            target_machine_id: request.target_machine_id,
            // Refused above: a cross-Mac create never names a full-access approval.
            full_access_approval_id: None,
        };
        let timeout =
            Duration::from_secs(u64::from(request.timeout_seconds.map_or(300, u32::from)));
        let result = tokio::select! {
            _ = context.ct.cancelled() => {
                return conversation_call_cancelled(OperationEffect::Unknown, Some(&operation_id));
            }
            result = self.application.conversations().conversation_create_remote_from_authenticated_session(
                provider_request,
                creator.clone(),
                request.workspace_id,
                timeout,
            ) => result,
        };
        match result {
            Ok(outcome) => match follow {
                None => conversation_create_tool_result(Ok(outcome), operation_id),
                Some(follow) => {
                    self.prompt_after_remote_create(creator, outcome, follow, timeout)
                        .await
                }
            },
            Err(error) => {
                let published = error.published_rejection();
                if let Some(data) = published.data.clone()
                    && let Ok(operation_failure) = serde_json::from_value::<
                        collaboration_protocol::ConversationOperationFailure,
                    >(data)
                {
                    conversation_create_tool_result(
                        Err(ConversationClientError::OperationFailure(Box::new(
                            operation_failure,
                        ))),
                        operation_id,
                    )
                } else {
                    failure(
                        collaboration_client::ClientError::Rejected {
                            code: published.code,
                            data: published.data,
                        },
                        OperationEffect::Unknown,
                    )
                }
            }
        }
    }
}
