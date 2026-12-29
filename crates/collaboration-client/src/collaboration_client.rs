//! The typed client for the collaboration API on this machine.
//!
//! A client reads the published version 4 manifest for the Router's identity and version,
//! then calls tools over the owner-only API socket. There is no handshake: each call stands
//! alone, and nothing is replayed after an uncertain answer.
use crate::api_connection::{
    ApiConnection, DEFAULT_CALL_TIMEOUT, ToolAnswer, rejection_from_tool_failure,
};
use collaboration_protocol::{
    EndpointInventory, MachineLabel, McpEndpoint, SERVICE_MANIFEST_VERSION, SchemaDigest,
    ServiceManifest, UuidIdentity,
};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{
    io::{self, Read},
    path::{Path, PathBuf},
    sync::Arc,
};
use switchboard_coordination_ports::message_tools::{
    MessageAddress, MessageAddressArguments, MessageInboxArguments, MessageInboxPage,
    MessageSendArguments, MessageSendOutcome, MessageStatusArguments, MessageToolResult,
    MessageWriteStatus,
};
use tokio::net::UnixStream;
use zeroize::Zeroizing;

const PERMISSION_DIAGNOSTIC_MESSAGE: &str = "Request automated approval review through your tool, or ask the user to grant the required command/socket access. Retry only after access is granted.";

#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    #[error("invalid collaboration request: {0}")]
    InvalidRequest(&'static str),
    #[error("unsupported protocol capability: {0}")]
    UnsupportedCapability(&'static str),
    #[error("collaboration API discovery failed at {stage}")]
    Discovery {
        stage: &'static str,
        source: std::io::Error,
    },
    #[error("collaboration API transport failed: {0}")]
    Transport(#[from] std::io::Error),
    #[error("collaboration API protocol violation: {0}")]
    Protocol(&'static str),
    #[error("collaboration API request timed out; no request was replayed")]
    Timeout,
    #[error("collaboration API request rejected with code {code}")]
    Rejected { code: i64, data: Option<Value> },
    /// The API was at its request limit: the request was not run and is safe to retry.
    #[error("collaboration API at capacity; the request was not run and is safe to retry")]
    Overloaded { message: String },
}

impl ClientError {
    /// The provider conversation failure this error carries: a conversation tool's typed
    /// rejection, or the API's admission overload in the conversation family's shape.
    #[must_use]
    pub fn conversation_failure(
        &self,
    ) -> Option<collaboration_protocol::ConversationOperationFailure> {
        match self {
            Self::Rejected {
                data: Some(data), ..
            } => serde_json::from_value(data.clone()).ok(),
            Self::Overloaded { message } => crate::admission_overload::conversation(message),
            _ => None,
        }
    }

    #[must_use]
    pub fn permission_diagnostic(&self) -> Option<collaboration_protocol::PermissionDiagnostic> {
        let Self::Discovery { stage, source } = self else {
            return None;
        };
        if source.kind() != std::io::ErrorKind::PermissionDenied {
            return None;
        }
        let stage = match *stage {
            "manifest-read" => collaboration_protocol::PermissionDiagnosticStage::ManifestRead,
            "directory-resolve" => {
                collaboration_protocol::PermissionDiagnosticStage::DirectoryResolve
            }
            "socket-resolve" => collaboration_protocol::PermissionDiagnosticStage::SocketResolve,
            "socket-connect" => collaboration_protocol::PermissionDiagnosticStage::SocketConnect,
            _ => return None,
        };
        Some(collaboration_protocol::PermissionDiagnostic {
            kind: collaboration_protocol::PermissionDiagnosticKind::PermissionDenied,
            stage,
            message: PERMISSION_DIAGNOSTIC_MESSAGE.to_owned(),
            next_action: collaboration_protocol::PermissionDiagnosticNextAction::RequestApproval,
        })
    }
}

/// The Router a client calls, as its published manifest names it.
#[derive(Clone, Debug)]
pub struct RouterIdentity {
    pub service_id: UuidIdentity,
    pub service_epoch: UuidIdentity,
    pub service_version: String,
    pub machine_label: MachineLabel,
    pub native_schema_digest: Option<SchemaDigest>,
}

/// A client of one Router's collaboration API.
#[derive(Clone)]
pub struct CollaborationClient {
    pub(crate) connection: ApiConnection,
    identity: RouterIdentity,
    directory: PathBuf,
}

impl CollaborationClient {
    /// Submits one direct write through the Router's collaboration API.
    pub async fn message_send(
        &self,
        arguments: MessageSendArguments,
    ) -> Result<MessageToolResult<MessageSendOutcome>, ClientError> {
        self.message_call("message_send", &arguments).await
    }

    /// Reads one sender-scoped write result without resubmitting the write.
    pub async fn message_status(
        &self,
        arguments: MessageStatusArguments,
    ) -> Result<MessageToolResult<MessageWriteStatus>, ClientError> {
        self.message_call("message_status", &arguments).await
    }

    /// Reads the calling session's direct-message address, as the message system stamps it.
    pub async fn message_address(
        &self,
        arguments: MessageAddressArguments,
    ) -> Result<MessageToolResult<MessageAddress>, ClientError> {
        match self.message_call("message_address", &arguments).await {
            // rmcp reports an absent tool as invalid_params with no data. The tool decodes any
            // input into a typed refusal, so a present tool never answers this way.
            Err(ClientError::Rejected {
                code: -32602,
                data: None,
            }) => Err(ClientError::UnsupportedCapability(
                "unknown tool message_address on the running Router",
            )),
            result => result,
        }
    }

    /// Reads the admitted session's current inbox and optionally acknowledges a prior page.
    pub async fn message_inbox(
        &self,
        arguments: MessageInboxArguments,
    ) -> Result<MessageToolResult<MessageInboxPage>, ClientError> {
        self.message_call("message_inbox", &arguments).await
    }

    /// Calls one session tool on the session endpoint.
    pub(crate) async fn session_call(
        &self,
        tool: &str,
        arguments: Value,
    ) -> Result<Value, ClientError> {
        self.connection
            .call(McpEndpoint::Session, tool, arguments)
            .await
    }

    /// Calls one direct-message tool on the coordination endpoint.
    async fn message_call<Args: Serialize, Outcome: DeserializeOwned>(
        &self,
        tool: &str,
        arguments: &Args,
    ) -> Result<MessageToolResult<Outcome>, ClientError> {
        let arguments = serde_json::to_value(arguments)
            .map_err(|_| ClientError::InvalidRequest("invalid message arguments"))?;
        match self
            .connection
            .answer_with_timeout(
                McpEndpoint::Coordination,
                tool,
                arguments,
                DEFAULT_CALL_TIMEOUT,
            )
            .await?
        {
            ToolAnswer::Success(value) => serde_json::from_value(value)
                .map_err(|_| ClientError::Protocol("invalid message result")),
            ToolAnswer::Failure(value) => {
                <MessageToolResult<Outcome> as serde::Deserialize>::deserialize(&value)
                    .map_err(|_| rejection_from_tool_failure(value))
            }
        }
    }

    /// Reads the manifest in `directory` and checks the API socket it names is reachable.
    pub async fn connect(directory: &Path, name: &str, version: &str) -> Result<Self, ClientError> {
        Self::connect_with_clock(
            directory,
            name,
            version,
            Arc::new(router_clock::SystemRuntimeClock::new()),
        )
        .await
    }

    /// Connects through the served API using the joined fixture's clock.
    #[cfg(feature = "test-support")]
    pub async fn connect_fixture(
        directory: &Path,
        name: &str,
        clock: Arc<dyn router_clock::RuntimeClock>,
    ) -> Result<Self, ClientError> {
        Self::connect_with_clock(directory, name, "1", clock).await
    }

    /// Presents the caller session's Hop 1 bearer token as `Authorization: Bearer` on
    /// every API call this client makes.
    #[must_use]
    pub fn with_bearer_token(mut self, bearer_token: Zeroizing<String>) -> Self {
        self.connection.set_bearer_token(bearer_token);
        self
    }

    /// Attaches a Hop 1 session bearer token to a fixture client's API calls.
    #[cfg(feature = "test-support")]
    #[must_use]
    pub fn with_fixture_bearer_token(self, bearer_token: String) -> Self {
        self.with_bearer_token(Zeroizing::new(bearer_token))
    }

    pub(crate) async fn connect_with_clock(
        directory: &Path,
        name: &str,
        version: &str,
        clock: Arc<dyn router_clock::RuntimeClock>,
    ) -> Result<Self, ClientError> {
        if !directory.is_absolute() {
            return Err(ClientError::Protocol("service directory must be absolute"));
        }
        let manifest = read_manifest(directory).map_err(|error| match error {
            ClientError::Transport(source) => ClientError::Discovery {
                stage: "manifest-read",
                source,
            },
            other => other,
        })?;
        let root = std::fs::canonicalize(directory).map_err(|source| ClientError::Discovery {
            stage: "directory-resolve",
            source,
        })?;
        let socket =
            std::fs::canonicalize(root.join(manifest.api.path.file_name())).map_err(|source| {
                ClientError::Discovery {
                    stage: "socket-resolve",
                    source,
                }
            })?;
        if socket.parent() != Some(root.as_path()) {
            return Err(ClientError::Protocol(
                "API socket escapes service directory",
            ));
        }
        let probe = router_clock::timeout(
            clock.as_ref(),
            DEFAULT_CALL_TIMEOUT,
            UnixStream::connect(&socket),
        )
        .await
        .map_err(|_| ClientError::Timeout)?
        .map_err(|source| ClientError::Discovery {
            stage: "socket-connect",
            source,
        })?;
        drop(probe);
        let socket = socket
            .to_str()
            .ok_or(ClientError::Protocol("API socket path must be UTF-8"))?;
        let service_version = String::from(manifest.service_version);
        crate::warn_on_router_version_mismatch(name, version, &service_version);
        crate::record_service_version(&service_version);
        Ok(Self {
            connection: ApiConnection::new(socket, clock),
            identity: RouterIdentity {
                service_id: manifest.service_id,
                service_epoch: manifest.service_epoch,
                service_version,
                machine_label: manifest.machine_label,
                native_schema_digest: manifest.native_schema_digest,
            },
            directory: root,
        })
    }

    #[must_use]
    pub fn identity(&self) -> &RouterIdentity {
        &self.identity
    }

    #[must_use]
    pub fn machine_label(&self) -> &MachineLabel {
        &self.identity.machine_label
    }

    /// The canonical service directory the manifest was read from.
    #[must_use]
    pub fn directory(&self) -> &Path {
        &self.directory
    }

    pub async fn list_sessions(
        &self,
        params: collaboration_protocol::NativeSessionListParams,
    ) -> Result<collaboration_protocol::NativeSessionListResult, ClientError> {
        if !(1..=100).contains(&params.page_size) {
            return Err(ClientError::InvalidRequest("invalid session page size"));
        }
        let value = self.session_call("sessions_list", json!(params)).await?;
        let result: collaboration_protocol::NativeSessionListResult = serde_json::from_value(value)
            .map_err(|_| ClientError::Protocol("invalid session inventory"))?;
        if result.endpoint != params.endpoint
            || result
                .sessions
                .iter()
                .any(|s| s.target.endpoint != params.endpoint)
            || result.sessions.len() > params.page_size as usize
        {
            return Err(ClientError::Protocol("inconsistent session inventory"));
        }
        Ok(result)
    }

    pub async fn list_provider_sessions(
        &self,
        params: collaboration_protocol::ProviderSessionListParams,
    ) -> Result<collaboration_protocol::ProviderSessionListResult, ClientError> {
        if !(1..=100).contains(&params.page_size) {
            return Err(ClientError::InvalidRequest(
                "invalid provider session page size",
            ));
        }
        let value = self
            .session_call("provider_sessions_list", json!(params))
            .await?;
        let result: collaboration_protocol::ProviderSessionListResult =
            serde_json::from_value(value)
                .map_err(|_| ClientError::Protocol("invalid provider session inventory"))?;
        if result.endpoint != params.endpoint
            || result.sessions.len() > params.page_size as usize
            || result
                .sessions
                .iter()
                .any(|row| row.target().endpoint != params.endpoint)
        {
            return Err(ClientError::Protocol(
                "inconsistent provider session inventory",
            ));
        }
        Ok(result)
    }

    pub async fn inspect_session(
        &self,
        target: &collaboration_protocol::SessionRef,
    ) -> Result<collaboration_protocol::NativeInspectResult, ClientError> {
        let params = collaboration_protocol::NativeInspectParams {
            target: target.clone(),
        };
        let result = self.session_call("session_inspect", json!(params)).await?;
        let result: collaboration_protocol::NativeInspectResult = serde_json::from_value(result)
            .map_err(|_| ClientError::Protocol("invalid inspection result"))?;
        if result.target != *target
            || result.generation.service_epoch != self.identity.service_epoch
            || result.thread.get("id").and_then(Value::as_str)
                != Some(String::from(target.session_id.clone()).as_str())
        {
            return Err(ClientError::Protocol("inconsistent inspection result"));
        }
        Ok(result)
    }

    pub async fn rename_session(
        &self,
        params: collaboration_protocol::NativeRenameParams,
    ) -> Result<collaboration_protocol::NativeRenameResult, ClientError> {
        let target = params.target.clone();
        let session = target.session_id.clone();
        let result = self
            .connection
            .call_on_session("session_rename", json!(params), session)
            .await?;
        let result: collaboration_protocol::NativeRenameResult = serde_json::from_value(result)
            .map_err(|_| ClientError::Protocol("invalid rename result"))?;
        if result.target != target {
            return Err(ClientError::Protocol("inconsistent rename result"));
        }
        Ok(result)
    }

    pub async fn interrupt_turn(
        &self,
        target: &collaboration_protocol::SessionRef,
        generation: &collaboration_protocol::CodexGeneration,
        turn_id: &str,
    ) -> Result<collaboration_protocol::NativeInterruptResult, ClientError> {
        let turn_id = collaboration_protocol::NonEmptyText::try_from(turn_id.to_owned())
            .map_err(|_| ClientError::InvalidRequest("invalid exact turn ID"))?;
        let params = collaboration_protocol::NativeInterruptParams {
            target: target.clone(),
            generation: generation.clone(),
            turn_id: turn_id.clone(),
        };
        let value = self.session_call("turn_interrupt", json!(params)).await?;
        let result: collaboration_protocol::NativeInterruptResult =
            serde_json::from_value(value)
                .map_err(|_| ClientError::Protocol("invalid interruption result"))?;
        if result.target != *target || result.generation != *generation || result.turn_id != turn_id
        {
            return Err(ClientError::Protocol("inconsistent interruption result"));
        }
        Ok(result)
    }

    /// Where the managed Codex accounts keep their sessions. `None` for a Router that is older
    /// than the managed accounts and does not know the call.
    pub async fn codex_account_folders(
        &self,
    ) -> Result<Option<collaboration_protocol::CodexAccountFolders>, ClientError> {
        let answer = self.session_call("codex_account_folders", json!({})).await;
        match answer {
            Err(ClientError::Rejected {
                code: -32602,
                data: None,
            }) => Ok(None),
            answer => serde_json::from_value(answer?)
                .map(Some)
                .map_err(|_| ClientError::Protocol("invalid Codex account folders")),
        }
    }

    /// Which Codex server on this Mac has the session. The programs are updated before the
    /// Router is restarted, so an older Router may not know this call. It has no account
    /// servers: every session is on the shared one.
    pub async fn codex_session_server(
        &self,
        request: collaboration_protocol::CodexSessionServerRequest,
    ) -> Result<collaboration_protocol::CodexSessionServer, ClientError> {
        let value = match self
            .session_call("codex_session_server", json!(request))
            .await
        {
            // rmcp reports an absent tool as invalid_params with no data. A refusal of our
            // own always has data.
            Err(ClientError::Rejected {
                code: -32602,
                data: None,
            }) => return Ok(collaboration_protocol::CodexSessionServer::Shared),
            answered => answered?,
        };
        serde_json::from_value(value)
            .map_err(|_| ClientError::Protocol("invalid Codex session server"))
    }

    /// The Codex server of this session, for work on it. The Router starts a stopped server of
    /// a managed account first, however long that takes.
    pub async fn open_codex_session_server(
        &self,
        session_id: collaboration_protocol::SessionId,
    ) -> Result<collaboration_protocol::CodexSessionServer, ClientError> {
        let request = collaboration_protocol::CodexSessionServerRequest {
            session_id: session_id.clone(),
            purpose: collaboration_protocol::CodexSessionServerPurpose::Open,
        };
        let answer = self
            .connection
            .call_on_session("codex_session_server", json!(request), session_id)
            .await?;
        serde_json::from_value(answer)
            .map_err(|_| ClientError::Protocol("invalid Codex session server"))
    }

    pub async fn list_endpoints(&self) -> Result<EndpointInventory, ClientError> {
        let value = self.session_call("endpoints_list", json!({})).await?;
        let result: EndpointInventory = serde_json::from_value(value)
            .map_err(|_| ClientError::Protocol("invalid endpoint inventory"))?;
        if result.service_epoch != self.identity.service_epoch
            || result.endpoints.len() > 64
            || result.sequence > 9_007_199_254_740_991
        {
            return Err(ClientError::Protocol("inconsistent endpoint inventory"));
        }
        Ok(result)
    }

    pub async fn installation_show(
        &self,
    ) -> Result<collaboration_protocol::InstallationIdentity, ClientError> {
        let value = match self.session_call("installation_show", json!({})).await {
            // rmcp reports an absent tool as invalid_params with no data. This
            // operation has no arguments, so our empty request cannot fail input validation.
            Err(ClientError::Rejected {
                code: -32602,
                data: None,
            }) => {
                return Err(ClientError::UnsupportedCapability(
                    "unknown tool installation_show on the running Router",
                ));
            }
            result => result?,
        };
        let identity: collaboration_protocol::InstallationIdentity = serde_json::from_value(value)
            .map_err(|_| ClientError::Protocol("invalid installation identity"))?;
        if identity.service_id != self.identity.service_id {
            return Err(ClientError::Protocol(
                "installation identity belongs to another Router",
            ));
        }
        Ok(identity)
    }
}

/// Reads the service manifest; only version 4 is read, and a version 3 one is refused with the
/// restart that replaces it.
pub(crate) fn read_manifest(directory: &Path) -> Result<ServiceManifest, ClientError> {
    let path = directory.join("service.json");
    let metadata = std::fs::symlink_metadata(&path)?;
    if !metadata.is_file() || metadata.len() > 65536 {
        return Err(ClientError::Protocol("invalid service manifest file"));
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(65537)
        .read_to_end(&mut bytes)?;
    if bytes.len() > 65536 {
        return Err(ClientError::Protocol("service manifest too large"));
    }
    let value: serde_json::Value = serde_json::from_slice(&bytes).map_err(|_| {
        ClientError::Transport(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid service manifest",
        ))
    })?;
    match value.get("version").and_then(serde_json::Value::as_u64) {
        Some(version) if version == u64::from(SERVICE_MANIFEST_VERSION) => {}
        Some(3) => {
            return Err(ClientError::Protocol(
                collaboration_protocol::SINGLE_ENDPOINT_MANIFEST_REFUSAL,
            ));
        }
        _ => {
            return Err(ClientError::Protocol(
                "unsupported service manifest version; expected version 4",
            ));
        }
    }
    serde_json::from_value(value).map_err(|error| {
        ClientError::Transport(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("invalid service manifest: {error}"),
        ))
    })
}

#[path = "collaboration_client_link_calls.rs"]
mod link_calls;

#[path = "collaboration_client_approval_calls.rs"]
mod approval_calls;
#[path = "collaboration_client_keep_warm_calls.rs"]
mod keep_warm_calls;
#[path = "remote_session_calls.rs"]
mod remote_session_calls;
#[path = "collaboration_client_schedule_calls.rs"]
mod schedule_calls;
#[path = "collaboration_client_wake_calls.rs"]
mod wake_calls;

#[cfg(test)]
mod tests {
    use super::CollaborationClient;

    /// What discovery answers for `manifest` written into a fresh service directory.
    async fn discovery_error(manifest: &serde_json::Value) -> String {
        let directory = tempfile::tempdir().expect("temporary service directory");
        std::fs::write(
            directory.path().join("service.json"),
            serde_json::to_vec(manifest).expect("manifest JSON"),
        )
        .expect("manifest fixture");
        match CollaborationClient::connect(directory.path(), "test-client", "1").await {
            Ok(_) => panic!("an old manifest must fail discovery"),
            Err(error) => error.to_string(),
        }
    }

    #[tokio::test]
    async fn a_version_two_manifest_is_refused_before_socket_resolution() {
        // Arrange
        let manifest = serde_json::json!({
            "version":2,
            "serviceId":"00000000-0000-4000-8000-000000000001",
            "serviceEpoch":"00000000-0000-4000-8000-000000000002",
            "machineLabel":"fixture-host",
            "control":{"transport":"unixJsonLines","path":"control.sock"},
            "controlSchemaDigest":format!("sha256:{}", "a".repeat(64)),
            "mcp":{"transport":"streamableHttp","url":"http://127.0.0.1:0/mcp"}
        });

        // Act
        let error = discovery_error(&manifest).await;

        // Assert
        assert_eq!(
            error,
            "collaboration API protocol violation: unsupported service manifest version; expected version 4"
        );
    }

    #[tokio::test]
    async fn a_version_three_manifest_is_refused_with_the_restart_that_replaces_it() {
        // Arrange
        let manifest = serde_json::json!({
            "version":3,
            "serviceId":"00000000-0000-4000-8000-000000000001",
            "serviceEpoch":"00000000-0000-4000-8000-000000000002",
            "machineLabel":"fixture-host",
            "serviceVersion":"0.1.40",
            "api":{"transport":"streamableHttpUnix","path":"control.sock"},
            "mcp":{"transport":"streamableHttp","url":"http://127.0.0.1:0/mcp"}
        });

        // Act
        let error = discovery_error(&manifest).await;

        // Assert
        assert_eq!(
            error,
            format!(
                "collaboration API protocol violation: {}",
                collaboration_protocol::SINGLE_ENDPOINT_MANIFEST_REFUSAL
            )
        );
    }
}
