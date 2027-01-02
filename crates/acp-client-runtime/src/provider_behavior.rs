//! Consumer-owned, synchronous provider interpretation and preparation contract.

use session_event_model::{PromptContent, ProviderSubmission, SkillView, ToolCallStatus};
use std::path::PathBuf;

pub use session_event_model::ProviderTurnInput;
pub use switchboard_harness_contracts::SessionWorkRoots;

/// What a load or resume rebuilds of the setup a session was created with
/// (D1 R18; owner Decision 3): the mode its create asked for, its scratch
/// folder and its work roots, built as a create builds them. The default
/// rebuilds nothing, as for a session recorded before these were kept: no
/// additional folders or provider metadata.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SessionRestoreSetup {
    pub requested_mode: Option<String>,
    pub scratch_folder: Option<PathBuf>,
    pub work_roots: SessionWorkRoots,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ModelMetadataSource {
    SessionMetadata,
    ConnectionRequest { method: &'static str },
    Unavailable,
}

/// A structured question protocol explicitly offered by this provider.
pub trait ProviderQuestionExtension: Send + Sync {
    fn method(&self) -> &'static str;
    fn decode_request(&self, params: &serde_json::Value) -> Option<ExtensionQuestionRequest>;
}

pub struct ExtensionQuestionRequest {
    pub tool_call_id: String,
    pub title: Option<String>,
    pub questions: Vec<ExtensionQuestionItem>,
    pub codec: std::sync::Arc<dyn ExtensionQuestionReplyCodec>,
}

pub struct ExtensionQuestionItem {
    pub id: String,
    pub prompt: String,
    pub options: Vec<ExtensionChoiceOption>,
    pub allow_multiple: bool,
}

pub struct ExtensionChoiceOption {
    pub id: String,
    pub label: String,
}

pub trait ExtensionQuestionReplyCodec: Send + Sync {
    fn encode_answered(&self, answers: &[(String, Vec<String>)]) -> serde_json::Value;
    fn encode_declined(&self) -> serde_json::Value;
    fn encode_cancelled(&self) -> serde_json::Value;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SilentRestoreRetry {
    pub first_attempt_timeout: std::time::Duration,
    /// Guidance for a load whose original request and retry both stayed silent.
    pub exhausted_message: Option<&'static str>,
}

pub trait ProviderBehavior: Send + Sync {
    /// Opt in only when overlapping loads on one connection are safe.
    fn silent_restore_retry(&self) -> Option<SilentRestoreRetry> {
        None
    }

    fn question_extension(&self) -> Option<&dyn ProviderQuestionExtension> {
        None
    }

    fn decode_connection_auth_status(
        &self,
        _method: &str,
        _params: &serde_json::Value,
    ) -> Option<session_event_model::ProviderAuthStatus> {
        None
    }

    fn initialization_authentication(&self) -> ProviderInitializationAuthentication;
    fn can_reuse_setting_confirmation(
        &self,
        kind: provider_session_machines::ProviderSettingKind,
    ) -> bool;
    /// Whether changing this setting affects other sessions on the same agent
    /// process. Restore leaves shared settings alone and reports any mismatch.
    fn setting_shared_across_sessions(
        &self,
        _kind: provider_session_machines::ProviderSettingKind,
    ) -> bool {
        false
    }
    fn model_metadata_source(&self) -> crate::ModelMetadataSource;
    fn decode_model_metadata(
        &self,
        value: &serde_json::Value,
    ) -> provider_session_machines::ModelReasoningMetadata;
    /// The agent's native mode, fallback and reporting policy for `auto`.
    fn auto_permission_mode(&self) -> crate::AutoPermissionMode;
    fn observe(&self, update: ProviderUpdate) -> Result<ProviderFacts, ProviderError>;
    fn prepare(&self, submission: ProviderSubmission) -> Result<Vec<PromptContent>, ProviderError>;
    fn compact(&self) -> Result<PreparedCompact, ProviderError>;

    /// The `_meta` a new session's request carries so the agent's own
    /// settings take the Router's work roots (D1 R18); the default sends
    /// none.
    fn session_new_meta(
        &self,
        _work_roots: &SessionWorkRoots,
    ) -> Option<serde_json::Map<String, serde_json::Value>> {
        None
    }

    /// Whether `candidate` names a call to tool `tool` on the Router-injected
    /// MCP server `server`, as this agent shapes MCP calls in
    /// `session/request_permission`. The runtime enforces the common fail-closed
    /// invariants (closed catalog, no `locations`, no `content`, JSON object
    /// `rawInput`, single `AllowOnce` option) before calling this.
    fn matches_router_mcp_tool_call(
        &self,
        _candidate: RouterMcpToolCallCandidate<'_>,
        _server: &str,
        _tool: &str,
    ) -> bool {
        false
    }

    /// The regular-expression dialect this agent compiles MCP tool schema
    /// `pattern`s with; JSON Schema's own ECMA-262 by default.
    fn mcp_tool_schema_patterns(&self) -> McpToolSchemaPatterns {
        McpToolSchemaPatterns::Ecma262
    }

    /// How a steer reaches this agent's running turn (D83). The default is
    /// the Router's own extension, used only where the agent advertises it.
    fn steer_wire(&self) -> SteerWire {
        SteerWire::RouterExtension
    }

    /// What one `session/update`, read while no turn runs, says about work the agent does
    /// by itself. The default knows no such work: without a mark for its end, a turn opened
    /// by a late message would stay open.
    fn own_turn_signal(&self, _update: &serde_json::Value) -> Option<OwnTurnSignal> {
        None
    }

    /// How this agent can hear that an ask ended although nobody refused it. The
    /// default keeps ACP's plain `cancelled`, for a program nobody has measured.
    fn no_answer_carrier(&self, _ask: UnansweredAskKind) -> NoAnswerCarrier {
        NoAnswerCarrier::Cancelled
    }

    /// How this agent hears that an ask could not be shown to a person (`CannotShow`).
    /// Defaults to [`Self::no_answer_carrier`]; overrides let a program whose ordinary
    /// permission cancellation stays silent still hear why an ask could not be shown.
    fn unshowable_carrier(&self, ask: UnansweredAskKind) -> NoAnswerCarrier {
        self.no_answer_carrier(ask)
    }

    /// Whether an error reply to a steer says that the agent took nothing in
    /// because it waits for the answer to one of its own asks. The default knows
    /// no such reply, and the steer's outcome stays unknown.
    fn steer_error_means_waiting_for_answer(&self, _code: i32, _message: &str) -> bool {
        false
    }

    /// Whether an error reply to a prompt says that the agent has lost the open session,
    /// while its connection goes on. The Router then ends the session's run, so that it can
    /// be loaded again. The default knows no such reply.
    fn prompt_error_means_session_lost(&self, _code: i32, _message: &str) -> Option<LostSession> {
        None
    }

    /// What a person can do about a refused start or restore, when this agent's typed
    /// reply says why. The agent's own text never goes into an answer.
    fn explain_session_refusal(
        &self,
        _code: i32,
        _data: Option<&serde_json::Value>,
    ) -> Option<&'static str> {
        None
    }

    /// Whether the adapter recognizes a missing session in an InvalidParams
    /// reply to load or resume for this exact ID.
    fn restore_invalid_params_means_session_not_found(
        &self,
        _requested_session_id: &str,
        _data: &serde_json::Value,
    ) -> bool {
        false
    }
}

/// Only these ACP kinds can describe a Router MCP call.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RouterMcpToolCallKind {
    Other,
    Execute,
}

/// Permission fields the provider can compare with one injected server and tool.
#[derive(Clone, Copy, Debug)]
pub struct RouterMcpToolCallCandidate<'a> {
    pub kind: RouterMcpToolCallKind,
    pub name: &'a str,
    pub title: &'a str,
    pub raw_input: &'a serde_json::Map<String, serde_json::Value>,
}

/// The dialect an agent compiles MCP tool schema `pattern`s with.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum McpToolSchemaPatterns {
    /// JSON Schema's ECMA-262: the Router's schemas as served.
    Ecma262,
    /// Go's RE2, which lacks `\uHHHH` escapes and lookaround. The Router serves
    /// compatible patterns over HTTP on request, and its stdio bridge rewrites them (UW-20).
    Re2,
}

/// What an agent's update says about a turn it runs by itself.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OwnTurnSignal {
    /// A piece of an answer, or a tool call.
    Works,
    /// The agent's result of that work.
    Ended,
}

/// How an agent lost an open session that it still has on disk.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LostSession {
    /// It was gone before the prompt came, which therefore had no effect.
    BeforeThePrompt,
    /// It went while the agent worked on the prompt. What was done by then is not known.
    DuringTheTurn,
}

/// How a steer reaches an agent's running turn.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SteerWire {
    /// The Router's `_session/steering` request with its `injected`,
    /// `promptRequired`, `startedNewTurn` or `failed` reply. Steering is
    /// offered only when the agent advertises `_meta.steering.supported`.
    RouterExtension,
    /// A second `session/prompt` while the turn's prompt is outstanding. The
    /// agent folds it into the running turn and settles the earlier prompt RPC
    /// at once; the turn ends with the last RPC's reply. Steering is offered
    /// whatever the agent advertises.
    ConcurrentPrompt,
}

/// What an agent asked for when nobody answered it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UnansweredAskKind {
    Permission,
    Question,
}

/// What an agent's model reads when its ask ended without an answer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NoAnswerCarrier {
    /// The words of a JSON-RPC error reach the model as the tool's result.
    ErrorCarriesReason,
    /// Every answer reads as a refusal, so the Router answers `cancelled` and
    /// corrects it with a message in the same session.
    CancelledThenMessage,
    /// `cancelled` alone, because it isn't false or nothing better is known.
    Cancelled,
}

/// Connection startup policy; the runtime owns advertised-method validation and ACP I/O.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProviderInitializationAuthentication {
    NotRequested,
    RequiredAgentMethod { method_id: &'static str },
}

/// Why a prompt wasn't dispatched. Each session refusal carries its one-line
/// answer: the state and the valid next steps (D1 M8).
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProviderDispatchRefusal {
    Behavior(ProviderError),
    Busy {
        answer: String,
    },
    SettingsUnresolved {
        answer: String,
    },
    /// The session isn't live on this connection: not loaded, or loading.
    NotLoaded {
        answer: String,
    },
    UnsupportedContent(&'static str),
}

#[derive(Clone, Debug)]
pub enum ProviderUpdate {
    SessionAdmitted,
    Commands {
        commands: Vec<ProviderCommand>,
        metadata: Option<serde_json::Value>,
    },
    ToolStatus {
        tool_id: String,
        status: ToolCallStatus,
        metadata: Option<serde_json::Value>,
    },
    SessionClosed,
}

#[derive(Clone, Debug)]
pub struct ProviderCommand {
    pub invocation_name: String,
    pub description: String,
    pub input_hint: Option<String>,
    pub metadata: Option<serde_json::Value>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ProviderFacts {
    pub skill_view: Option<SkillView>,
    pub offered_commands: Vec<session_event_model::OfferedCommand>,
    pub compaction: Option<ProviderCompactionHint>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CompactionTrigger {
    Manual,
    Automatic,
    Unlabelled,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProviderCompactionHint {
    pub tool_id: String,
    pub status: ToolCallStatus,
    pub trigger: CompactionTrigger,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PreparedCompact {
    Prompt(Vec<PromptContent>),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum ProviderError {
    #[error("invalid or stale skill selection")]
    InvalidSelection,
    #[error("provider does not support this operation or input form")]
    Unsupported,
    #[error("provider skill source is unavailable")]
    SourceUnavailable,
    #[error("provider metadata is malformed")]
    MalformedMetadata,
}

#[cfg(test)]
#[path = "provider_behavior_test.rs"]
mod tests;
