//! Conversation tools that open a carrier session: create, load, prompt, cancel,
//! create-and-prompt and bounded observation.
//!
//! They run the same carrier clients the CLIs do, inside the Host: a Codex conversation or
//! observation runs on its carrier socket; a provider conversation or observation runs on the
//! Router's own operations.
use super::{
    BoundedObservationRequest, BoundedObservationResult, CallToolResult, CollaborationMcpServer,
    ConversationCancelInput, ConversationClient, ConversationClientError,
    ConversationCreateOutcome, ConversationCreatePromptOutcome,
    ConversationCreatePromptToolRequest, ConversationCreateToolRequest,
    ConversationLoadToolRequest, ConversationOperationResult, ConversationOperationSubmission,
    ConversationPromptToolRequest, Duration, McpToolOutput, OperationEffect, Parameters,
    conversation_call_cancelled, conversation_create_tool_result, conversation_tool_result,
    conversation_tool_results::conversation_prompt_tool_result, failure, operation_error_result,
    structured_result, tool, tool_router,
};
use router_clock::{ClockInstant, RuntimeClock};

#[tool_router(router = carrier_tool_router, vis = "pub(super)")]
impl CollaborationMcpServer {
    #[tool(name = "conversation_create", description = "Creates one conversation through its advertised client. Requires a caller UUIDv7 operationId and exact endpoint, working directory, access, and creator; approver defaults to creator. model and effort are required for Codex endpoints. Claude, Cursor, and Antigravity require mode: auto, or a mode the agent offers; they accept advertised model, effort, and fast values and default fast to off when offered. fork and rootMessageId are Codex-only and rejected for provider endpoints. Returns created with target or pending with the inspectable operation ID.", output_schema = rmcp::handler::server::tool::schema_for_type::<McpToolOutput<ConversationCreateOutcome>>())]
    pub(super) async fn conversation_create(
        &self,
        Parameters(mut request): Parameters<ConversationCreateToolRequest>,
        context: rmcp::service::RequestContext<rmcp::service::RoleServer>,
    ) -> CallToolResult {
        request.create.default_approver();
        let operation_id = request.create.operation_id.clone();
        let endpoint = request.create.endpoint.clone();
        let timeout_seconds = request.timeout_seconds.map_or(300, u32::from);
        let timeout = Duration::from_secs(u64::from(timeout_seconds));
        let is_remote = request.target_machine_id.is_some();
        if !is_remote && endpoint.service_id != *self.application.service_id() {
            return conversation_create_tool_result(
                Err(ConversationClientError::InvalidInput(
                    "cross-Mac session creation requires an explicit targetMachineId",
                )),
                operation_id,
            );
        }
        if is_remote {
            // Refused before authentication and before anything reaches Central.
            if let Err(error) = request.remote_input_refusal() {
                return conversation_create_tool_result(Err(error), operation_id);
            }
            if timeout.is_zero() || !request.create.working_directory.is_absolute() {
                return conversation_create_tool_result(
                    Err(ConversationClientError::InvalidInput(
                        "create requires a positive timeout and absolute working directory",
                    )),
                    operation_id,
                );
            }
        } else if let Err(error) =
            ConversationClient::validate_create_input(&request.create, timeout)
        {
            return conversation_create_tool_result(Err(error), operation_id);
        }
        let authenticated = super::caller_auth::authenticated_caller(&context);
        let creator = match super::caller_auth::resolve_authenticated_create_caller(
            &authenticated,
            &request.create.created_by,
            operation_id.clone(),
        ) {
            Ok(creator) => creator,
            Err(refused) => return *refused,
        };
        if is_remote {
            return self
                .conversation_create_remote(request, creator, context)
                .await;
        }
        if self.mcp_token_authenticator.is_some()
            && creator.is_none()
            && is_managed_create_endpoint(&endpoint)
        {
            return self.unproven_managed_create_error(&request.create.created_by, &operation_id);
        }
        let access =
            self.create_carrier_access(creator.map(|creator| (creator, request.workspace_id)));
        let connected = tokio::select! {
            _ = context.ct.cancelled() => {
                return conversation_call_cancelled(OperationEffect::None, Some(&operation_id));
            }
            connected = ConversationClient::connect(&access, &endpoint) => connected,
        };
        let result = match connected {
            Ok(client) => {
                tokio::select! {
                    _ = context.ct.cancelled() => {
                        return conversation_call_cancelled(OperationEffect::Unknown, Some(&operation_id));
                    }
                    result = client
                    .create(
                        request.create,
                        Duration::from_secs(u64::from(timeout_seconds)),
                    )
                    => result,
                }
            }
            Err(ConversationClientError::Client(error)) => {
                return failure(error, OperationEffect::None);
            }
            Err(error) => Err(error),
        };
        conversation_create_tool_result(result, operation_id)
    }

    #[tool(name = "conversation_load", description = "Loads one conversation through its advertised client using an exact target, working directory, access and requester. External providers require a caller UUIDv7 operation ID; Codex load must omit it because it is not inspectable. Returns a completed settlement or an inspectable provider operation when pending; uncertain work is never replayed.", output_schema = rmcp::handler::server::tool::schema_for_type::<McpToolOutput<ConversationOperationResult>>())]
    pub(super) async fn conversation_load(
        &self,
        Parameters(request): Parameters<ConversationLoadToolRequest>,
        context: rmcp::service::RequestContext<rmcp::service::RoleServer>,
    ) -> CallToolResult {
        let operation_id = request.load.operation_id.clone();
        if let Err(kind) = self
            .application
            .conversations()
            .guard_session_work(
                &request.load.target,
                None,
                operation_id.as_ref(),
                collaboration_protocol::ProviderOperationKind::ConversationLoad,
            )
            .await
        {
            return super::caller_auth::saved_state_refusal(kind, operation_id.as_ref());
        }
        let endpoint = request.load.target.endpoint.clone();
        let timeout =
            Duration::from_secs(u64::from(request.timeout_seconds.map_or(300, u32::from)));
        let connected = tokio::select! {
            _ = context.ct.cancelled() => {
                return conversation_call_cancelled(OperationEffect::None, operation_id.as_ref());
            }
            connected = ConversationClient::connect(&self.carrier_access, &endpoint) => connected,
        };
        let result = match connected {
            Ok(client) => {
                if let Err(error) =
                    client.validate_operation_id(&endpoint, operation_id.as_ref(), "load")
                {
                    return conversation_tool_result::<ConversationOperationResult>(
                        Err(error),
                        operation_id,
                    );
                }
                tokio::select! {
                _ = context.ct.cancelled() => {
                    return conversation_call_cancelled(OperationEffect::Unknown, operation_id.as_ref());
                }
                result = client.load(request.load, timeout) => result,
                }
            }
            Err(ConversationClientError::Client(error)) => {
                return failure(error, OperationEffect::None);
            }
            Err(error) => Err(error),
        };
        conversation_tool_result(result, operation_id)
    }

    #[tool(name = "conversation_prompt", description = "Prompts one conversation through its advertised client. External providers require a caller UUIDv7 operation ID; Codex prompt must omit it because it is not inspectable. A wait deadline or caller cancellation detaches from a running Codex turn without interrupting it. The result records a completed turn, a running Codex turn, a steer that joined the running turn or started a new one, or a pending provider operation.", output_schema = rmcp::handler::server::tool::schema_for_type::<McpToolOutput<ConversationOperationResult>>())]
    pub(super) async fn conversation_prompt(
        &self,
        Parameters(request): Parameters<ConversationPromptToolRequest>,
        context: rmcp::service::RequestContext<rmcp::service::RoleServer>,
    ) -> CallToolResult {
        let operation_id = request.prompt.operation_id.clone();
        let authenticated = super::caller_auth::authenticated_caller(&context);
        let caller = match &authenticated {
            collaboration_contracts::McpAuthenticatedCaller::Session(bound) => Some(bound),
            collaboration_contracts::McpAuthenticatedCaller::Unproven => None,
        };
        if let Err(kind) = self
            .application
            .conversations()
            .guard_session_work(
                &request.prompt.target,
                caller,
                operation_id.as_ref(),
                collaboration_protocol::ProviderOperationKind::ConversationPrompt,
            )
            .await
        {
            return super::caller_auth::saved_state_refusal(kind, operation_id.as_ref());
        }
        let endpoint = request.prompt.target.endpoint.clone();
        let timeout =
            Duration::from_secs(u64::from(request.timeout_seconds.map_or(300, u32::from)));
        let connected = tokio::select! {
            _ = context.ct.cancelled() => {
                return conversation_call_cancelled(OperationEffect::None, operation_id.as_ref());
            }
            connected = ConversationClient::connect(&self.carrier_access, &endpoint) => connected,
        };
        let client = match connected {
            Ok(client) => client,
            Err(ConversationClientError::Client(error)) => {
                return failure(error, OperationEffect::None);
            }
            Err(error) => {
                return conversation_tool_result::<ConversationOperationResult>(
                    Err(error),
                    operation_id,
                );
            }
        };
        if let Err(error) = client.validate_operation_id(&endpoint, operation_id.as_ref(), "prompt")
        {
            return conversation_tool_result::<ConversationOperationResult>(
                Err(error),
                operation_id,
            );
        }
        let result = if matches!(&client, ConversationClient::ExternalProvider(_)) {
            tokio::select! {
                _ = context.ct.cancelled() => {
                    return conversation_call_cancelled(OperationEffect::Unknown, operation_id.as_ref());
                }
                result = client.prompt(request.prompt, timeout, context.ct.clone()) => result,
            }
        } else {
            client.prompt(request.prompt, timeout, context.ct).await
        };
        conversation_prompt_tool_result(result, operation_id)
    }

    #[tool(name = "conversation_cancel", description = "Requests cancellation of one exact conversation operation. Requires a new operation ID and the target operation, conversation, and requester; accepted cancellation is distinct from confirmed cessation. Codex ACP reports unsupportedCapability with a turn interrupt fix.", output_schema = rmcp::handler::server::tool::schema_for_type::<McpToolOutput<ConversationOperationSubmission>>())]
    pub(super) async fn conversation_cancel(
        &self,
        Parameters(request): Parameters<ConversationCancelInput>,
        context: rmcp::service::RequestContext<rmcp::service::RoleServer>,
    ) -> CallToolResult {
        let operation_id = request.operation_id.clone();
        let endpoint = request.target.endpoint.clone();
        let connected = tokio::select! {
            _ = context.ct.cancelled() => {
                return conversation_call_cancelled(OperationEffect::None, Some(&operation_id));
            }
            connected = ConversationClient::connect(&self.carrier_access, &endpoint) => connected,
        };
        let result = match connected {
            Ok(client) if matches!(&client, ConversationClient::ExternalProvider(_)) => {
                tokio::select! {
                    _ = context.ct.cancelled() => {
                        return conversation_call_cancelled(OperationEffect::Unknown, Some(&operation_id));
                    }
                    result = client.cancel(request) => result,
                }
            }
            Ok(client) => client.cancel(request).await,
            Err(ConversationClientError::Client(error)) => {
                return failure(error, OperationEffect::None);
            }
            Err(error) => Err(error),
        };
        conversation_tool_result(result, Some(operation_id))
    }

    #[tool(name = "conversation_create_and_prompt", description = "Creates a fresh conversation and prompts it through the advertised client. model and effort are required for Codex endpoints. Claude, Cursor, and Antigravity require mode: auto, or a mode the agent offers; they accept advertised model, effort, and fast values and default fast to off when offered. fork and rootMessageId are Codex-only and rejected for provider endpoints. The create operation ID is inspectable; provider prompt requires a second caller UUIDv7 ID, while Codex prompt omits it because it is not inspectable. The result names a pending create or the prompt settlement. A completed turn is not an assignment verdict or peer reply; cancellation never silently replays a submission.", output_schema = rmcp::handler::server::tool::schema_for_type::<McpToolOutput<ConversationCreatePromptOutcome>>())]
    pub(super) async fn conversation_create_and_prompt(
        &self,
        Parameters(mut request): Parameters<ConversationCreatePromptToolRequest>,
        context: rmcp::service::RequestContext<rmcp::service::RoleServer>,
    ) -> CallToolResult {
        request.input.create.default_approver();
        let operation_id = request.input.create.operation_id.clone();
        let authenticated = super::caller_auth::authenticated_caller(&context);
        let creator = match super::caller_auth::resolve_authenticated_create_caller(
            &authenticated,
            &request.input.create.created_by,
            operation_id.clone(),
        ) {
            Ok(creator) => creator,
            Err(refused) => return *refused,
        };
        if self.mcp_token_authenticator.is_some()
            && creator.is_none()
            && is_managed_create_endpoint(&request.input.create.endpoint)
        {
            return self
                .unproven_managed_create_error(&request.input.create.created_by, &operation_id);
        }
        let access =
            self.create_carrier_access(creator.map(|creator| (creator, request.workspace_id)));
        let timeout =
            Duration::from_secs(u64::from(request.timeout_seconds.map_or(300, u32::from)));
        let result =
            ConversationClient::create_and_prompt(&access, request.input, timeout, context.ct)
                .await;
        conversation_tool_result(result, Some(operation_id))
    }

    #[tool(name = "events_observe", description = "Explicitly attaches to one conversation and returns bounded call-local events. Each event is also streamed as a notifications/codexRouter/observationEvent notification ({event, cursor}) while the call is open; the result still lists every event. Provider history ends at snapshotEnd before live events. Continue with afterSequence, epoch and generation.serviceEpoch as serviceEpoch. An invalid continuation requires resync. Concurrent sends have no ordering guarantee relative to attachment.", output_schema = rmcp::handler::server::tool::schema_for_type::<McpToolOutput<BoundedObservationResult>>())]
    pub(super) async fn events_observe(
        &self,
        Parameters(request): Parameters<BoundedObservationRequest>,
        context: rmcp::service::RequestContext<rmcp::service::RoleServer>,
    ) -> CallToolResult {
        let clock = self.application.observation().clock();
        let deadline = observation_deadline(clock, request.timeout_seconds);
        let (observed, mut streamed) = tokio::sync::mpsc::unbounded_channel();
        let observation = collaboration_client::SessionObservation::observe_bounded(
            &self.carrier_access,
            request,
            context.ct.clone(),
            Some(observed),
        );
        let peer = &context.peer;
        let notify = |event| notify_observed_event(peer, event);
        match stream_observed_events(clock, deadline, &mut streamed, observation, notify).await {
            Ok(value) => structured_result(Ok(value), OperationEffect::None),
            Err(error) => {
                let (failure, target, turn_id) = error.into_parts();
                operation_error_result(failure, target, turn_id)
            }
        }
    }
}

/// When an observation of `timeout_seconds` must have ended. A bound too large to represent
/// fails the observation's own validation, so no event is ever delivered against it.
fn observation_deadline(clock: &dyn RuntimeClock, timeout_seconds: u64) -> ClockInstant {
    let now = clock.monotonic_now();
    now.checked_add(Duration::from_secs(timeout_seconds))
        .unwrap_or(now)
}

/// Runs one observation, sending each event it observes to the caller as an
/// `observationEvent` notification while the call is open, then answers its result. rmcp
/// answers the call as an SSE stream once a notification precedes the result.
///
/// Delivery never holds the observation back and never outlives the call's bound. It runs
/// beside the observation, one notification in flight at a time so they arrive in order, and
/// once the observation has ended it continues only until `deadline`. A reader too slow for
/// its notifications loses only their early arrival: the result lists every event.
async fn stream_observed_events<TResult, TSent>(
    clock: &dyn RuntimeClock,
    deadline: ClockInstant,
    streamed: &mut tokio::sync::mpsc::UnboundedReceiver<
        collaboration_protocol::ObservationEventNotification,
    >,
    observation: impl std::future::Future<Output = TResult>,
    notify: impl Fn(collaboration_protocol::ObservationEventNotification) -> TSent,
) -> TResult
where
    TSent: std::future::Future<Output = ()>,
{
    let mut observation = std::pin::pin!(observation);
    let mut delivery = std::pin::pin!(async {
        while let Some(event) = streamed.recv().await {
            notify(event).await;
        }
    });
    let (result, delivered) = tokio::select! {
        biased;
        result = &mut observation => (result, false),
        // Delivery ends only once the observation has dropped its sender.
        () = &mut delivery => (observation.await, true),
    };
    if !delivered {
        let _unsent_after_the_bound = router_clock::timeout_at(clock, deadline, delivery).await;
    }
    result
}

impl CollaborationMcpServer {
    fn unproven_managed_create_error(
        &self,
        created_by: &collaboration_client::ConversationActor,
        operation_id: &collaboration_protocol::OperationId,
    ) -> CallToolResult {
        super::caller_auth::unproven_create_error(
            self.mcp_token_authenticator.as_deref(),
            created_by,
            operation_id,
            "managed provider conversation creation requires Hop 1 MCP session authentication",
        )
    }

    async fn conversation_create_remote(
        &self,
        request: ConversationCreateToolRequest,
        creator: Option<collaboration_contracts::AuthenticatedSessionCreator>,
        context: rmcp::service::RequestContext<rmcp::service::RoleServer>,
    ) -> CallToolResult {
        use collaboration_client::ConversationActor;
        use collaboration_protocol::{
            ConversationCreateRequest, ProviderIdentity, ProviderRequestedPolicy,
            ProviderRequestedSettings, ProviderWorkingDirectory,
        };
        use collaboration_service::collaboration_rejection::CollaborationRejection as _;

        let operation_id = request.create.operation_id.clone();
        let Some(creator) = creator else {
            return super::caller_auth::unproven_create_error(
                self.mcp_token_authenticator.as_deref(),
                &request.create.created_by,
                &operation_id,
                "cross-Mac conversation creation requires an authenticated Hop 1 MCP session",
            );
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
                creator,
                request.workspace_id,
                timeout,
            ) => result,
        };
        match result {
            Ok(outcome) => conversation_create_tool_result(Ok(outcome), operation_id),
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

fn is_managed_create_endpoint(endpoint: &collaboration_protocol::EndpointRef) -> bool {
    let endpoint_id = String::from(endpoint.endpoint_id.clone());
    endpoint_id == "codex-local"
        || collaboration_protocol::ProviderKind::from_canonical_endpoint_id(&endpoint_id).is_some()
}

async fn notify_observed_event(
    peer: &rmcp::service::Peer<rmcp::service::RoleServer>,
    event: collaboration_protocol::ObservationEventNotification,
) {
    let Ok(params) = serde_json::to_value(&event) else {
        return;
    };
    // A caller that has gone cannot receive it; the result still lists the event.
    let _sent = peer
        .send_notification(rmcp::model::ServerNotification::CustomNotification(
            rmcp::model::CustomNotification::new(
                collaboration_protocol::OBSERVATION_EVENT_NOTIFICATION,
                Some(params),
            ),
        ))
        .await;
}

#[cfg(test)]
#[path = "carrier_tools_test.rs"]
mod notification_delivery_tests;
