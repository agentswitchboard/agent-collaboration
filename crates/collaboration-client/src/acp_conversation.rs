//! Reusable ACP conversation client; native process and translation ownership stay server-side.
use crate::conversation_contract::{
    ConversationCreatePromptError, ConversationCreatePromptRequest, ConversationCreatePromptResult,
    ConversationCreateRequest, ConversationCreateResult, ConversationEnd, ConversationEvent,
    ConversationPromptRequest, ExistingConversationPromptError, ExistingConversationPromptRequest,
    ExistingConversationPromptResult, PublicPromptContent,
};
use crate::{AcpTransportConnection, ClientError, ProviderPromptOutput};
use collaboration_protocol::{
    AcpSchemaCatalog, ConversationOutputUnavailableReason, EndpointId, EndpointRef,
    ProviderPromptStopReason, SessionId, SessionRef,
};
use serde::Deserialize as _;
use serde_json::{Value, json};
use std::{collections::BTreeSet, path::Path, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::UnixStream,
};
use tokio_util::sync::CancellationToken;

const FRAME_LIMIT: usize = 64 * 1024 * 1024;

/// What happens to the agent's setup updates (history replay and session notices)
/// while a session opens. Streaming callers receive them; aggregate prompts keep
/// none, so they also ask the adapter not to replay history.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SetupUpdateDelivery {
    StreamToCaller,
    Discard,
}
pub struct AcpConversation {
    stream: BufReader<UnixStream>,
    frame: Vec<u8>,
    schemas: AcpSchemaCatalog,
    endpoint: EndpointRef,
    service_directory: std::path::PathBuf,
    access: crate::CollaborationAccess,
    clock: std::sync::Arc<dyn router_clock::RuntimeClock>,
    target: Option<SessionRef>,
    session_ready: bool,
    next_id: u64,
    callbacks: BTreeSet<String>,
    pending_updates: Vec<Value>,
    pending_bytes: usize,
    load_supported: bool,
    failed: bool,
    pub(crate) permission_differences: Vec<collaboration_protocol::PermissionDifference>,
    /// The actual permission mode a created Codex session reported (R3).
    pub(crate) permission_mode: Option<collaboration_protocol::CodexPermissionModeReport>,
}
impl AcpConversation {
    pub async fn create_and_prompt(
        access: &crate::CollaborationAccess,
        request: ConversationCreatePromptRequest,
        cancel: CancellationToken,
    ) -> Result<ConversationCreatePromptResult, ConversationCreatePromptError> {
        request
            .prompt
            .validate()
            .map_err(|source| crate::OperationError::before_dispatch("validation", None, source))?;
        validate_conversation_create_request(&request.create)
            .map_err(|source| crate::OperationError::before_dispatch("validation", None, source))?;
        if request.create.session.is_some() || request.create.fork.is_some() {
            return Err(crate::OperationError::before_dispatch(
                "validation",
                None,
                ClientError::InvalidRequest(
                    "create-and-prompt requires a fresh conversation request",
                ),
            ));
        }
        let endpoint_id = request.create.endpoint.endpoint_id.clone();
        let mut conversation = Self::connect_with_context(access, endpoint_id).await?;
        validate_conversation_endpoint(conversation.endpoint(), &request.create.endpoint)
            .map_err(|source| crate::OperationError::before_dispatch("validation", None, source))?;
        let mut output = None;
        let mut permission_required = false;
        let mut prompt_result = None;
        let mut emit = |event| {
            match event {
                ConversationEvent::SessionUpdate { .. } => {}
                ConversationEvent::PermissionRequired(_) => permission_required = true,
                ConversationEvent::PromptResult { result, .. } => {
                    output = Some(codex_final_reply_output(&result)?);
                    prompt_result = Some(result);
                }
                ConversationEvent::SessionReady(_) => {}
            }
            Ok(())
        };
        let (target, end) = conversation
            .open_and_prompt_with_setup_updates(
                &request.create,
                request.prompt,
                cancel,
                &mut emit,
                SetupUpdateDelivery::Discard,
            )
            .await?;
        Ok(ConversationCreatePromptResult {
            target,
            end,
            output: output.unwrap_or_else(unavailable_codex_output),
            permission_required,
            result: prompt_result,
        })
    }

    pub async fn open_and_prompt(
        &mut self,
        create: &ConversationCreateRequest,
        prompt: ConversationPromptRequest,
        cancel: CancellationToken,
        emit: &mut impl FnMut(ConversationEvent) -> Result<(), ClientError>,
    ) -> Result<(SessionRef, ConversationEnd), ConversationCreatePromptError> {
        self.open_and_prompt_with_setup_updates(
            create,
            prompt,
            cancel,
            emit,
            SetupUpdateDelivery::StreamToCaller,
        )
        .await
    }

    async fn open_and_prompt_with_setup_updates(
        &mut self,
        create: &ConversationCreateRequest,
        prompt: ConversationPromptRequest,
        cancel: CancellationToken,
        emit: &mut impl FnMut(ConversationEvent) -> Result<(), ClientError>,
        setup_updates: SetupUpdateDelivery,
    ) -> Result<(SessionRef, ConversationEnd), ConversationCreatePromptError> {
        prompt
            .validate()
            .map_err(|source| crate::OperationError::before_dispatch("validation", None, source))?;
        let target = self
            .open_session_with_context(create, emit, setup_updates)
            .await?;
        let end = self
            .prompt_and_wait(prompt, cancel, emit)
            .await
            .map_err(|source| {
                crate::OperationError::after_dispatch("prompt", Some(target.clone()), None, source)
            })?;
        Ok((target, end))
    }

    pub async fn prompt_existing(
        access: &crate::CollaborationAccess,
        request: ExistingConversationPromptRequest,
        cancel: CancellationToken,
    ) -> Result<ExistingConversationPromptResult, ExistingConversationPromptError> {
        let requested_target = request.target.clone();
        request.prompt.validate().map_err(|source| {
            crate::OperationError::before_dispatch(
                "validation",
                Some(requested_target.clone()),
                source,
            )
        })?;
        let endpoint = requested_target.endpoint.clone();
        let mut conversation = Self::connect_with_context(access, endpoint.endpoint_id.clone())
            .await
            .map_err(|error| error.with_known_target(requested_target.clone()))?;
        conversation
            .prompt_existing_on_connection(request, cancel)
            .await
    }

    pub async fn prompt_existing_on_connection(
        &mut self,
        request: ExistingConversationPromptRequest,
        cancel: CancellationToken,
    ) -> Result<ExistingConversationPromptResult, ExistingConversationPromptError> {
        let requested_target = request.target.clone();
        request.prompt.validate().map_err(|source| {
            crate::OperationError::before_dispatch(
                "validation",
                Some(requested_target.clone()),
                source,
            )
        })?;
        let endpoint = requested_target.endpoint.clone();
        validate_conversation_endpoint(self.endpoint(), &endpoint).map_err(|source| {
            crate::OperationError::before_dispatch(
                "validation",
                Some(requested_target.clone()),
                source,
            )
        })?;
        let mut output = None;
        let mut permission_required = false;
        let mut prompt_result = None;
        let mut emit = |event| {
            match event {
                ConversationEvent::SessionUpdate { .. } => {}
                ConversationEvent::PermissionRequired(_) => permission_required = true,
                ConversationEvent::PromptResult { result, .. } => {
                    output = Some(codex_final_reply_output(&result)?);
                    prompt_result = Some(result);
                }
                ConversationEvent::SessionReady(_) => {}
            }
            Ok(())
        };
        let create = ConversationCreateRequest {
            operation_id: collaboration_protocol::OperationId::generate(),
            endpoint,
            cwd: request.cwd,
            session: Some(request.target.session_id.clone()),
            fork: None,
            model: None,
            effort: request.prompt.effort.clone(),
            access: None,
            created_by: None,
            approver: None,
            root_message_id: None,
            mode: None,
        };
        let target = tokio::select! {
            biased;
            opened = self.open_session_with_context(
                &create,
                &mut emit,
                SetupUpdateDelivery::Discard,
            ) => opened?,
            () = cancel.cancelled() => {
                return Err(crate::OperationError::before_dispatch(
                    "load",
                    Some(requested_target),
                    ClientError::InvalidRequest(
                        "cancelled while the session was loading; the prompt was not sent",
                    ),
                ));
            }
        };
        let end = self
            .prompt_and_wait(request.prompt, cancel, &mut emit)
            .await
            .map_err(|source| {
                crate::OperationError::after_dispatch("prompt", Some(target.clone()), None, source)
            })?;
        Ok(ExistingConversationPromptResult {
            target,
            end,
            output: output.unwrap_or_else(unavailable_codex_output),
            permission_required,
            result: prompt_result,
        })
    }

    #[must_use]
    pub fn endpoint(&self) -> &EndpointRef {
        &self.endpoint
    }
    pub async fn connect(
        access: &crate::CollaborationAccess,
        endpoint_id: EndpointId,
    ) -> Result<Self, ClientError> {
        Self::connect_with_context(access, endpoint_id)
            .await
            .map_err(crate::OperationError::into_source)
    }

    pub async fn connect_with_context(
        access: &crate::CollaborationAccess,
        endpoint_id: EndpointId,
    ) -> Result<Self, crate::OperationError> {
        let transport = AcpTransportConnection::connect(access, endpoint_id)
            .await
            .map_err(|source| crate::OperationError::before_dispatch("connect", None, source))?;
        if String::from(transport.schema_digest.clone())
            != format!("sha256:{}", collaboration_protocol::ACP_SCHEMA_DIGEST)
        {
            return Err(crate::OperationError::before_dispatch(
                "connect",
                None,
                ClientError::UnsupportedCapability("ACP schema profile"),
            ));
        }
        let schemas = AcpSchemaCatalog::load().map_err(|_| {
            crate::OperationError::before_dispatch(
                "initialize",
                None,
                ClientError::Protocol("ACP schema unavailable"),
            )
        })?;
        let mut client = Self {
            stream: BufReader::new(transport.stream),
            frame: Vec::new(),
            schemas,
            endpoint: transport.endpoint,
            service_directory: access.directory().to_owned(),
            access: access.clone(),
            clock: std::sync::Arc::new(router_clock::SystemRuntimeClock::new()),
            target: None,
            session_ready: false,
            next_id: 0,
            callbacks: BTreeSet::new(),
            pending_updates: Vec::new(),
            pending_bytes: 0,
            load_supported: false,
            failed: false,
            permission_differences: Vec::new(),
            permission_mode: None,
        };
        let initialize = json!({"protocolVersion":1,"clientCapabilities":{},"clientInfo":{"name":"agent-collaboration","version":env!("CARGO_PKG_VERSION")}});
        client
            .validate("InitializeRequest", &initialize)
            .map_err(|source| crate::OperationError::before_dispatch("initialize", None, source))?;
        let result = client
            .request(
                "initialize",
                initialize,
                None,
                SetupUpdateDelivery::StreamToCaller,
                "InitializeRequest",
                "InitializeResponse",
            )
            .await
            .map_err(|source| crate::OperationError::before_dispatch("initialize", None, source))?;
        if result.get("protocolVersion") != Some(&json!(1)) {
            return Err(crate::OperationError::before_dispatch(
                "initialize",
                None,
                ClientError::Protocol("unsupported ACP version"),
            ));
        }
        client.load_supported = result
            .pointer("/agentCapabilities/loadSession")
            .and_then(Value::as_bool)
            == Some(true);
        Ok(client)
    }
    pub async fn prompt(
        &mut self,
        text: &str,
        effort: Option<&str>,
        timeout: Duration,
        cancel: CancellationToken,
        emit: &mut impl FnMut(ConversationEvent) -> Result<(), ClientError>,
    ) -> Result<ConversationEnd, ClientError> {
        if cancel.is_cancelled() {
            return Ok(ConversationEnd::Cancelled);
        }
        tokio::time::Instant::now()
            .checked_add(timeout)
            .ok_or(ClientError::InvalidRequest("invalid prompt deadline"))?;
        if !self.session_ready {
            return Err(ClientError::Protocol("ACP session setup has not completed"));
        }
        let target = self
            .target
            .clone()
            .ok_or(ClientError::Protocol("ACP session not opened"))?;
        let session = String::from(target.session_id.clone());
        let id = self
            .submit(
                "session/prompt",
                json!({"sessionId":session,"prompt":[{"type":"text","text":text}],"_meta":{"codexRouter":router_metadata_effort(effort)}}),
                "PromptRequest",
            )
            .await?;
        let deadline = tokio::time::Instant::now()
            .checked_add(timeout)
            .ok_or(ClientError::InvalidRequest("invalid prompt deadline"))?;
        loop {
            let frame = tokio::select! {
                _=cancel.cancelled()=>return Ok(ConversationEnd::Detached),
                _=tokio::time::sleep_until(deadline)=>return Ok(ConversationEnd::Detached),
                frame=self.read()=>frame?,
            };
            if frame.get("method").is_some() {
                if let Some(update) = self.handle_callback(&frame).await? {
                    emit(ConversationEvent::SessionUpdate {
                        target: target.clone(),
                        update,
                    })?;
                }
                if frame.get("method").and_then(Value::as_str) == Some("session/request_permission")
                {
                    emit(ConversationEvent::PermissionRequired(target.clone()))?;
                }
                continue;
            }
            let result = self.response(frame, &id, "PromptResponse")?;
            let end = prompt_end(&result)?;
            emit(ConversationEvent::PromptResult {
                target,
                end,
                result,
            })?;
            return Ok(end);
        }
    }
    /// Forwards caller text without an envelope, then waits for the ACP response.
    pub async fn prompt_and_wait(
        &mut self,
        request: ConversationPromptRequest,
        cancel: CancellationToken,
        emit: &mut impl FnMut(ConversationEvent) -> Result<(), ClientError>,
    ) -> Result<ConversationEnd, ClientError> {
        request.validate()?;
        if self.target.is_none() {
            return Err(ClientError::Protocol("ACP session not opened"));
        }
        self.prompt(
            conversation_prompt_text(&request.message),
            request.effort.as_deref(),
            Duration::from_secs(request.timeout_seconds),
            cancel,
            emit,
        )
        .await
    }

    async fn request(
        &mut self,
        method: &str,
        params: Value,
        loads: Option<&SessionId>,
        setup_updates: SetupUpdateDelivery,
        input: &str,
        output: &str,
    ) -> Result<Value, ClientError> {
        let id = self.submit(method, params, input).await?;
        let (access, clock) = (self.access.clone(), self.clock.clone());
        // Only a load can need a server that is not running yet.
        let loads = loads.cloned();
        let is_starting = move || -> futures_util::future::BoxFuture<'static, bool> {
            let (access, loads) = (access.clone(), loads.clone());
            Box::pin(async move {
                let Some(session) = loads else {
                    return false;
                };
                let Ok(router) = access.endpoint_directory("agent-collaboration").await else {
                    return false;
                };
                let ask = crate::server_start_wait::asks_for(session);
                crate::server_start_wait::says_starting(&router.codex_session_server(ask).await)
            })
        };
        let answer = async {
            loop {
                let frame = self.read().await?;
                if frame.get("method").is_some() {
                    if let Some(update) = self.handle_callback(&frame).await?
                        && setup_updates == SetupUpdateDelivery::StreamToCaller
                    {
                        self.pending_bytes += serde_json::to_vec(&update)
                            .map_err(|_| ClientError::Protocol("ACP update encoding failed"))?
                            .len();
                        if self.pending_bytes > FRAME_LIMIT || self.pending_updates.len() >= 1024 {
                            return Err(ClientError::Protocol("ACP setup updates overflow"));
                        }
                        self.pending_updates.push(update);
                    }
                } else {
                    return self.response(frame, &id, output);
                }
            }
        };
        crate::server_start_wait::answer_or_starting(clock.as_ref(), answer, is_starting)
            .await
            .map_err(|_| ClientError::Timeout)?
    }
    async fn submit(
        &mut self,
        method: &str,
        params: Value,
        input: &str,
    ) -> Result<String, ClientError> {
        if self.failed {
            return Err(ClientError::Protocol(
                "ACP connection has an unsettled request",
            ));
        }
        self.validate(input, &params)?;
        if self.next_id >= 65536 {
            return Err(ClientError::Protocol("ACP request budget exhausted"));
        }
        let id = format!("conversation-{}", self.next_id);
        self.next_id += 1;
        self.failed = true;
        self.write(&json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
            .await?;
        Ok(id)
    }
    fn response(&mut self, frame: Value, id: &str, output: &str) -> Result<Value, ClientError> {
        if frame.get("id").and_then(Value::as_str) != Some(id) {
            return Err(ClientError::Protocol("unexpected ACP response ID"));
        }
        match (frame.get("result"), frame.get("error")) {
            (Some(value), None) => {
                self.validate(output, value)?;
                self.failed = false;
                Ok(value.clone())
            }
            (None, Some(error)) => {
                self.validate("Error", error)?;
                let code = error
                    .get("code")
                    .and_then(Value::as_i64)
                    .ok_or(ClientError::Protocol("invalid ACP error"))?;
                self.failed = false;
                Err(ClientError::Rejected {
                    code,
                    data: error.get("data").cloned(),
                })
            }
            _ => Err(ClientError::Protocol("invalid ACP response")),
        }
    }
    async fn handle_callback(&mut self, frame: &Value) -> Result<Option<Value>, ClientError> {
        let params = frame
            .get("params")
            .ok_or(ClientError::Protocol("missing ACP parameters"))?;
        match frame.get("method").and_then(Value::as_str) {
            Some("session/update") if frame.get("id").is_none() => {
                self.validate("SessionNotification", params)?;
                self.check_session(params)?;
                Ok(Some(
                    params
                        .get("update")
                        .ok_or(ClientError::Protocol("missing ACP update"))?
                        .clone(),
                ))
            }
            Some("session/request_permission") => {
                self.validate("RequestPermissionRequest", params)?;
                self.check_session(params)?;
                let id = frame
                    .get("id")
                    .filter(|id| id.is_string() || id.is_number())
                    .ok_or(ClientError::Protocol("invalid permission ID"))?;
                if self.callbacks.len() >= 65536 || !self.callbacks.insert(id.to_string()) {
                    return Err(ClientError::Protocol("reused ACP permission ID"));
                }
                self.write(
                    &json!({"jsonrpc":"2.0","id":id,"result":{"outcome":{"outcome":"cancelled"}}}),
                )
                .await?;
                Ok(None)
            }
            _ => Err(ClientError::Protocol("unsupported ACP callback")),
        }
    }
    fn check_session(&self, params: &Value) -> Result<(), ClientError> {
        if let Some(target) = &self.target
            && params.get("sessionId").and_then(Value::as_str)
                != Some(String::from(target.session_id.clone()).as_str())
        {
            return Err(ClientError::Protocol("ACP session scope mismatch"));
        }
        Ok(())
    }
    fn validate(&mut self, name: &str, value: &Value) -> Result<(), ClientError> {
        if self
            .schemas
            .validate(name, value)
            .map_err(|_| ClientError::Protocol("ACP schema unavailable"))?
        {
            Ok(())
        } else {
            Err(ClientError::Protocol("ACP payload rejected by schema"))
        }
    }
    async fn write(&mut self, value: &Value) -> Result<(), ClientError> {
        let mut bytes =
            serde_json::to_vec(value).map_err(|_| ClientError::Protocol("ACP encoding failed"))?;
        if bytes.len() > FRAME_LIMIT {
            return Err(ClientError::Protocol("ACP frame too large"));
        }
        bytes.push(b'\n');
        tokio::time::timeout(
            Duration::from_secs(30),
            self.stream.get_mut().write_all(&bytes),
        )
        .await
        .map_err(|_| ClientError::Timeout)??;
        Ok(())
    }
    async fn read(&mut self) -> Result<Value, ClientError> {
        loop {
            let buffer = self.stream.fill_buf().await?;
            if buffer.is_empty() {
                return Err(ClientError::Protocol("ACP connection closed"));
            }
            let end = buffer.iter().position(|b| *b == b'\n');
            let count = end.unwrap_or(buffer.len());
            if count > FRAME_LIMIT.saturating_sub(self.frame.len()) {
                return Err(ClientError::Protocol("ACP frame too large"));
            }
            self.frame.extend_from_slice(
                buffer
                    .get(..count)
                    .ok_or(ClientError::Protocol("ACP frame boundary"))?,
            );
            self.stream.consume(count + usize::from(end.is_some()));
            if end.is_some() {
                let value: Value = serde_json::from_slice(&std::mem::take(&mut self.frame))
                    .map_err(|_| ClientError::Protocol("invalid ACP JSON"))?;
                if value.get("jsonrpc").and_then(Value::as_str) != Some("2.0") || !value.is_object()
                {
                    return Err(ClientError::Protocol("invalid ACP envelope"));
                }
                return Ok(value);
            }
        }
    }
}

pub(crate) fn prompt_stop_reason(result: &Value) -> Result<ProviderPromptStopReason, ClientError> {
    let reason = result
        .get("stopReason")
        .ok_or(ClientError::Protocol("missing ACP prompt stop reason"))?;
    ProviderPromptStopReason::deserialize(reason)
        .map_err(|_| ClientError::Protocol("invalid ACP prompt stop reason"))
}

fn prompt_end(result: &Value) -> Result<ConversationEnd, ClientError> {
    Ok(match prompt_stop_reason(result)? {
        ProviderPromptStopReason::Cancelled => ConversationEnd::Cancelled,
        _ => ConversationEnd::Completed,
    })
}

fn conversation_prompt_text(message: &PublicPromptContent) -> &str {
    match message {
        PublicPromptContent::Agent { text, .. } | PublicPromptContent::HumanUser { text } => {
            text.as_str()
        }
    }
}

fn codex_final_reply_output(result: &Value) -> Result<ProviderPromptOutput, ClientError> {
    let final_reply = result
        .get("_meta")
        .and_then(Value::as_object)
        .and_then(|metadata| metadata.get("codex-router/finalReply"));
    let Some(final_reply) = final_reply else {
        return Ok(unavailable_codex_output());
    };
    serde_json::from_value(final_reply.clone())
        .map_err(|_| ClientError::Protocol("invalid Codex final reply metadata"))
}

fn unavailable_codex_output() -> ProviderPromptOutput {
    ProviderPromptOutput::Unavailable {
        reason: ConversationOutputUnavailableReason::NotRetained,
    }
}

fn validate_conversation_endpoint(
    observed: &EndpointRef,
    requested: &EndpointRef,
) -> Result<(), ClientError> {
    if observed != requested {
        return Err(ClientError::InvalidRequest(
            "conversation endpoint belongs to another service",
        ));
    }
    Ok(())
}

fn validate_conversation_create_request(
    request: &ConversationCreateRequest,
) -> Result<(), ClientError> {
    if !request.cwd.is_absolute() {
        return Err(ClientError::InvalidRequest("ACP cwd must be absolute"));
    }
    if request.session.is_some() && request.fork.is_some() {
        return Err(ClientError::InvalidRequest(
            "session and fork cannot be selected together",
        ));
    }
    if request.session.is_some()
        && (request.model.is_some()
            || request.access.is_some()
            || request.created_by.is_some()
            || request.approver.is_some()
            || request.root_message_id.is_some())
    {
        return Err(ClientError::InvalidRequest(
            "existing session cannot change creation settings",
        ));
    }
    if request.session.is_none()
        && request.fork.is_none()
        && (request.model.is_none() || request.effort.is_none() || request.access.is_none())
    {
        return Err(ClientError::InvalidRequest(
            "new conversation requires model, effort, and access",
        ));
    }
    if request.session.is_none() {
        let created_by = request
            .created_by
            .as_ref()
            .ok_or(ClientError::InvalidRequest(
                "new or forked conversation requires createdBy",
            ))?;
        let approver = request
            .approver
            .as_ref()
            .ok_or(ClientError::InvalidRequest(
                "new or forked conversation requires approver",
            ))?;
        if created_by.endpoint.service_id != request.endpoint.service_id
            || approver.endpoint.service_id != request.endpoint.service_id
        {
            return Err(ClientError::InvalidRequest(
                "conversation identities belong to another service",
            ));
        }
    }
    Ok(())
}

/// Creates the session's scratch folder if needed and records this use, holding
/// the scope's lock shared so the Host's scratch sweep never removes it midway.
async fn prepare_session_scratch(path: &Path) -> Result<(), ClientError> {
    let path = path.to_owned();
    tokio::task::spawn_blocking(move || codex_native_integration::prepare_scratch_scope(&path))
        .await
        .map_err(|_| ClientError::Protocol("scratch preparation did not complete"))??;
    Ok(())
}

/// Creates the project directories write-restricted access declares writable.
///
/// Workspace-write already owns the worktree, so Router must not materialize
/// `tmp/` or `docs/wip/` in it on that path.
fn prepare_project_write_areas(cwd: &Path, access: Option<&str>) -> std::io::Result<()> {
    if access != Some("write-restricted") {
        return Ok(());
    }
    std::fs::create_dir_all(cwd.join("tmp"))?;
    std::fs::create_dir_all(cwd.join("docs/wip"))
}

/// Omits the effort key entirely when the caller selected none, so the adapter
/// reads absence rather than a null it would have to interpret.
fn router_metadata_effort(effort: Option<&str>) -> Value {
    effort.map_or_else(|| json!({}), |effort| json!({"effort": effort}))
}

fn session_scratch_scope() -> String {
    format!("session-{}", uuid::Uuid::now_v7())
}

#[cfg(test)]
#[path = "acp_conversation_tests.rs"]
mod tests;

#[path = "acp_session_setup.rs"]
mod acp_session_setup;
pub use acp_session_setup::{codex_session_new_params, prepare_codex_session_new};
