//! Fresh Codex session creation and effective-configuration evidence for ACP.
use crate::{AcpSchemaCatalog, McpConfiguration};
use codex_native_integration::{NativeOperation, NativePayloadSchemas, NativeProtocolConnection};
use collaboration_protocol::{
    CodexGeneration, OperationId, RouterAccess, SettingsObservation, SettingsObservationSource,
    SettingsUnavailableReason,
};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Debug, thiserror::Error)]
pub enum SessionSetupError {
    #[error("native session has an active turn")]
    Busy,
    #[error("native resume returned invalid thread activity status")]
    NativeThreadStatusUnavailable,
    #[error("native cancellation remains unresolved")]
    CancellationUnresolved,
    #[error("invalid ACP session parameters")]
    InvalidParameters,
    #[error("native session effective configuration differs from requested configuration")]
    ConfigurationMismatch,
    #[error("requested model {requested} but native runtime reported {effective}")]
    ModelMismatch {
        requested: String,
        effective: String,
    },
    #[error("requested access {requested} but native runtime reported {effective}")]
    AccessMismatch {
        requested: String,
        effective: String,
    },
    #[error("native session creation outcome unknown")]
    OutcomeUnknown,
    #[error("native session request rejected")]
    NativeRejected,
    #[error("session connection unavailable")]
    Unavailable,
    #[error("the session was not opened, because the Router cannot give it its tools: {reason}")]
    ToolServersUnavailable { reason: String },
    #[error("session schema unavailable")]
    SchemaUnavailable,
    #[error("Router host location {location} is unavailable for session grants")]
    HostLocationsUnavailable { location: String },
}
mod codex_permission_mode;
mod native_failure;
mod router_permission_profile;
use native_failure::{map_native_failure, map_thread_failure};
/// Retains one connection and a receipt minted only by successful fresh thread/start.
mod session_load_adoption;
use router_permission_profile::{RouterSessionProfile, access_name};
pub(crate) use session_load_adoption::{NativeThreadActivity, native_thread_activity};

#[cfg(test)]
#[path = "session_creation_pinned_native_test.rs"]
mod pinned_native_tests;

pub struct AcpSessionBinding {
    pub(crate) approvals: Option<crate::CodexApprovals>,
    pub(crate) session_id: String,
    pub(crate) generation: CodexGeneration,
    // Assigned by the route admitted to this native generation.
    admission_retirement: Option<tokio_util::sync::CancellationToken>,
    presence_lease: Option<crate::session_presence::SessionPresenceLease>,
    pub(crate) materialized: bool,
    working_directory: PathBuf,
    configuration: Option<McpConfiguration>,
    pub(crate) connection: NativeProtocolConnection,
    pub(crate) schemas: Arc<NativePayloadSchemas>,
    pub(crate) requested_access: Option<String>,
    pub(crate) settings_observation: SettingsObservation,
    pub(crate) permission_differences: Vec<collaboration_protocol::PermissionDifference>,
    pub(crate) created_profile: Option<CreatedSessionProfile>,
    /// The permission mode the creator asked for; absent on load and resume.
    pub(crate) requested_mode: Option<String>,
    /// The reasoning effort the resumed thread already carried, when the native
    /// resume reported one. Absent for a thread this connection created.
    pub(crate) persisted_effort: Option<String>,
}

/// The profile and scratch lease belong to the live binding created by Router.
pub(crate) struct CreatedSessionProfile {
    pub(crate) access: RouterAccess,
    pub(crate) scratch_lease: crate::ScratchScopeLease,
}

mod setup_validation;
pub use setup_validation::CreateActorPolicy;
pub(crate) use setup_validation::validate_create_actors;
use setup_validation::{normalized_directory, router_model_choice};

/// The source thread's own model and reasoning effort, for a fork that named none.
#[derive(Default)]
struct InheritedChoice {
    model: Option<String>,
    effort: Option<String>,
}

/// Reads the source thread once, before the fork is dispatched.
async fn read_thread_choice(
    connection: &mut NativeProtocolConnection,
    schemas: &NativePayloadSchemas,
    thread_id: &str,
) -> Result<InheritedChoice, SessionSetupError> {
    let read = connection
        .request_validated(
            schemas,
            NativeOperation::ReadThread,
            json!({"threadId":thread_id,"includeTurns":false}),
        )
        .await
        .map_err(map_native_failure)?;
    let thread = read
        .get("thread")
        .ok_or(SessionSetupError::OutcomeUnknown)?;
    Ok(InheritedChoice {
        model: thread
            .get("model")
            .and_then(Value::as_str)
            .map(str::to_owned),
        effort: thread
            .get("reasoningEffort")
            .and_then(Value::as_str)
            .map(str::to_owned),
    })
}

pub struct SessionSetupInputs {
    pub actor_policy: CreateActorPolicy,
    pub connection: NativeProtocolConnection,
    pub schemas: Arc<NativePayloadSchemas>,
    pub generation: CodexGeneration,
    pub params: Value,
    pub operation_id: Option<OperationId>,
    pub recorder: std::sync::Arc<dyn crate::ConversationOperationRecorder>,
    /// Told when the binding opens and later drops its scratch scope.
    pub scratch_scopes: std::sync::Arc<dyn crate::ScratchScopeRegister>,
}
impl AcpSessionBinding {
    pub async fn create(
        catalog: &mut AcpSchemaCatalog,
        inputs: SessionSetupInputs,
    ) -> Result<Self, SessionSetupError> {
        Self::create_with_server_settings(catalog, inputs, &serde_json::Map::new()).await
    }

    pub(crate) async fn create_with_server_settings(
        catalog: &mut AcpSchemaCatalog,
        mut inputs: SessionSetupInputs,
        server_settings: &serde_json::Map<String, Value>,
    ) -> Result<Self, SessionSetupError> {
        if !catalog
            .validate("NewSessionRequest", &inputs.params)
            .map_err(|_| SessionSetupError::SchemaUnavailable)?
        {
            return Err(SessionSetupError::InvalidParameters);
        }
        let cwd = inputs
            .params
            .get("cwd")
            .and_then(Value::as_str)
            .ok_or(SessionSetupError::InvalidParameters)?;
        let choice = router_model_choice(&inputs.params, inputs.actor_policy)?;
        let expected_cwd = normalized_directory(cwd).await?;
        let servers = inputs
            .params
            .get("mcpServers")
            .and_then(Value::as_array)
            .ok_or(SessionSetupError::InvalidParameters)?;
        let configuration = McpConfiguration::parse(catalog, servers)
            .map_err(|_| SessionSetupError::InvalidParameters)?;
        let mut directories = Vec::new();
        if let Some(value) = inputs.params.get("additionalDirectories") {
            for directory in value
                .as_array()
                .ok_or(SessionSetupError::InvalidParameters)?
            {
                directories.push(
                    normalized_directory(
                        directory
                            .as_str()
                            .ok_or(SessionSetupError::InvalidParameters)?,
                    )
                    .await?,
                );
            }
        }
        // A fork without an explicit choice inherits the source thread's own
        // model and reasoning effort, read once before the fork is dispatched.
        let inherited = match choice.fork_thread_id {
            Some(fork_thread_id) if choice.model.is_none() || choice.effort.is_none() => {
                read_thread_choice(&mut inputs.connection, &inputs.schemas, fork_thread_id).await?
            }
            _ => InheritedChoice::default(),
        };
        let model = match choice.model {
            Some(model) => model.to_owned(),
            None => inherited
                .model
                .clone()
                .ok_or(SessionSetupError::InvalidParameters)?,
        };
        let effort = match choice.effort {
            Some(effort) => Some(effort.to_owned()),
            None => inherited.effort.clone(),
        };
        let mut native = json!({
            "cwd":expected_cwd,
            "experimentalRawEvents":false,
            "model":model,
            "allowProviderModelFallback":false,
            "threadSource":"user",
            "config":{}
        });
        if let (Some(config), Some(effort)) = (
            native.get_mut("config").and_then(Value::as_object_mut),
            effort.as_ref(),
        ) {
            config.insert("model_reasoning_effort".into(), json!(effort));
        }
        let fields = native
            .as_object_mut()
            .ok_or(SessionSetupError::InvalidParameters)?;
        let profile = RouterSessionProfile::for_session(
            choice.access,
            &expected_cwd,
            Path::new(choice.scratch_path),
        )
        .await?;
        fields.insert("permissions".into(), json!(profile.name()));
        // Actions outside the sandbox come to the Router as approvals (R6);
        // Codex's automatic reviewer would refuse them with no question asked.
        fields.insert("approvalsReviewer".into(), json!("user"));
        if let Some(config) = configuration.native_overrides(server_settings) {
            let target = fields
                .get_mut("config")
                .and_then(Value::as_object_mut)
                .ok_or(SessionSetupError::InvalidParameters)?;
            let values = config
                .as_object()
                .ok_or(SessionSetupError::InvalidParameters)?;
            target.extend(values.clone());
        }
        fields
            .get_mut("config")
            .and_then(Value::as_object_mut)
            .ok_or(SessionSetupError::InvalidParameters)?
            .extend(profile.native_config());
        if !directories.is_empty() {
            fields.insert("runtimeWorkspaceRoots".into(), json!(directories));
        }
        let mut connection = inputs.connection;
        let operation = if choice.fork_thread_id.is_some() {
            NativeOperation::ForkThread
        } else {
            NativeOperation::StartThread
        };
        if let Some(fork_thread_id) = choice.fork_thread_id {
            fields.insert("threadId".into(), json!(fork_thread_id));
            fields.insert("excludeTurns".into(), json!(true));
        }
        if let Some(operation_id) = &inputs.operation_id {
            inputs
                .recorder
                .before_native_dispatch(operation_id)
                .await
                .map_err(|_| SessionSetupError::Unavailable)?;
        }
        let result = connection
            .request_validated(&inputs.schemas, operation, native)
            .await;
        let result = result.map_err(|error| map_thread_failure(error, &mut connection))?;
        if result.get("model").and_then(Value::as_str) != Some(model.as_str()) {
            return Err(SessionSetupError::ModelMismatch {
                requested: model.clone(),
                effective: result
                    .get("model")
                    .and_then(Value::as_str)
                    .unwrap_or("<missing>")
                    .to_owned(),
            });
        }
        let settings_observation = observe_settings(
            &result,
            if choice.fork_thread_id.is_some() {
                SettingsObservationSource::ThreadFork
            } else {
                SettingsObservationSource::ThreadStart
            },
            Some(choice.access),
        );
        let permission_differences = profile.observed_differences(&result);
        let effective_cwd = result
            .get("cwd")
            .and_then(Value::as_str)
            .ok_or(SessionSetupError::OutcomeUnknown)?;
        if normalized_directory(effective_cwd).await? != expected_cwd {
            return Err(SessionSetupError::ConfigurationMismatch);
        }
        let thread = result
            .get("thread")
            .ok_or(SessionSetupError::OutcomeUnknown)?;
        if normalized_directory(
            thread
                .get("cwd")
                .and_then(Value::as_str)
                .ok_or(SessionSetupError::OutcomeUnknown)?,
        )
        .await?
            != expected_cwd
        {
            return Err(SessionSetupError::ConfigurationMismatch);
        }
        if !directories.is_empty() {
            let values = result
                .get("runtimeWorkspaceRoots")
                .and_then(Value::as_array)
                .ok_or(SessionSetupError::ConfigurationMismatch)?;
            let mut actual = Vec::with_capacity(values.len());
            for value in values {
                actual.push(
                    normalized_directory(
                        value
                            .as_str()
                            .ok_or(SessionSetupError::ConfigurationMismatch)?,
                    )
                    .await?,
                );
            }
            if actual != directories {
                return Err(SessionSetupError::ConfigurationMismatch);
            }
        }
        let session_id = thread
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .ok_or(SessionSetupError::OutcomeUnknown)?
            .to_owned();
        let created_profile = CreatedSessionProfile {
            access: choice.access,
            scratch_lease: crate::ScratchScopeLease::open(
                &inputs.scratch_scopes,
                Path::new(choice.scratch_path),
            ),
        };
        Ok(Self {
            approvals: None,
            session_id,
            generation: inputs.generation,
            admission_retirement: None,
            presence_lease: None,
            materialized: false,
            working_directory: expected_cwd,
            configuration: Some(configuration),
            connection,
            schemas: inputs.schemas,
            requested_access: Some(access_name(choice.access).to_owned()),
            settings_observation,
            permission_differences,
            created_profile: Some(created_profile),
            requested_mode: choice.requested_mode.map(str::to_owned),
            persisted_effort: None,
        })
    }
    #[must_use]
    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    pub(crate) fn admit(
        &mut self,
        session_id: collaboration_protocol::SessionId,
        retirement: tokio_util::sync::CancellationToken,
        presence: Option<&crate::CodexSessionPresence>,
    ) {
        self.presence_lease = presence.map(|index| index.claim(session_id, retirement.clone()));
        self.admission_retirement = Some(
            self.presence_lease
                .as_ref()
                .map_or(retirement, |lease| lease.claim.as_ref().clone()),
        );
    }
    #[must_use]
    pub fn is_unmaterialized(&self) -> bool {
        !self.materialized
    }
    /// The admission signal follows an unmaterialized binding while its holder lends it out.
    #[must_use]
    pub fn admission_retirement(&self) -> Option<&tokio_util::sync::CancellationToken> {
        self.admission_retirement.as_ref()
    }

    #[must_use]
    pub fn is_retired(&self) -> bool {
        self.admission_retirement()
            .is_some_and(tokio_util::sync::CancellationToken::is_cancelled)
    }
    #[must_use]
    pub fn generation(&self) -> &CodexGeneration {
        &self.generation
    }
    #[must_use]
    pub fn permission_differences(&self) -> &[collaboration_protocol::PermissionDifference] {
        &self.permission_differences
    }
    pub fn connection_mut(&mut self) -> &mut NativeProtocolConnection {
        &mut self.connection
    }
    #[must_use]
    pub fn new_session_result(&self) -> Value {
        let mut fields = self.setup_fields();
        fields.insert("sessionId".into(), json!(self.session_id));
        Value::Object(fields)
    }
    pub(crate) fn setup_result(&self) -> Value {
        Value::Object(self.setup_fields())
    }
    /// The permission mode this created session runs in, from native's read-back.
    /// `None` for a session this connection did not create with a Router access.
    pub(crate) fn permission_mode_report(
        &self,
    ) -> Option<collaboration_protocol::CodexPermissionModeReport> {
        let access = self.created_profile.as_ref()?.access;
        Some(codex_permission_mode::codex_permission_mode(
            access,
            self.requested_mode.as_deref(),
            &self.settings_observation,
            &self.permission_differences,
        ))
    }
    fn setup_fields(&self) -> serde_json::Map<String, Value> {
        let mut router = serde_json::Map::new();
        if !self.permission_differences.is_empty() {
            router.insert(
                "permissionDifferences".into(),
                json!(self.permission_differences),
            );
        }
        if let Some(report) = self.permission_mode_report() {
            router.insert("permissionMode".into(), json!(report));
        }
        let mut fields = serde_json::Map::new();
        if !router.is_empty() {
            fields.insert("_meta".into(), json!({"codexRouter": router}));
        }
        fields
    }
    /// Empty configuration permits attachment to an existing native session without
    /// claiming that this adapter installed its configuration.
    pub async fn load_existing(
        catalog: &mut AcpSchemaCatalog,
        inputs: SessionSetupInputs,
    ) -> Result<(Self, Vec<Value>), SessionSetupError> {
        Self::load_existing_guarded(catalog, inputs, None, None, None).await
    }
    pub(crate) async fn load_existing_guarded(
        catalog: &mut AcpSchemaCatalog,
        inputs: SessionSetupInputs,
        barrier: Option<&crate::CancellationBarrier>,
        tool_servers: Option<&crate::RouterThreadServers>,
        drain: Option<&crate::orphan_drain::DrainContext>,
    ) -> Result<(Self, Vec<Value>), SessionSetupError> {
        if !catalog
            .validate("LoadSessionRequest", &inputs.params)
            .map_err(|_| SessionSetupError::SchemaUnavailable)?
        {
            return Err(SessionSetupError::InvalidParameters);
        }
        let servers = inputs
            .params
            .get("mcpServers")
            .and_then(Value::as_array)
            .ok_or(SessionSetupError::InvalidParameters)?;
        let requested = McpConfiguration::parse(catalog, servers)
            .map_err(|_| SessionSetupError::InvalidParameters)?;
        if !requested.is_empty() {
            return Err(SessionSetupError::ConfigurationMismatch);
        }
        let session_id = inputs
            .params
            .get("sessionId")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .ok_or(SessionSetupError::InvalidParameters)?
            .to_owned();
        let working_directory = normalized_directory(
            inputs
                .params
                .get("cwd")
                .and_then(Value::as_str)
                .ok_or(SessionSetupError::InvalidParameters)?,
        )
        .await?;
        let mut session = Self {
            approvals: None,
            session_id,
            generation: inputs.generation.clone(),
            admission_retirement: None,
            presence_lease: None,
            materialized: true,
            working_directory,
            configuration: None,
            connection: inputs.connection,
            schemas: inputs.schemas,
            requested_access: None,
            settings_observation: unavailable_settings(
                SettingsUnavailableReason::NoRecordedAccessRoute,
            ),
            created_profile: None,
            persisted_effort: None,
            permission_differences: Vec::new(),
            requested_mode: None,
        };
        let response = session
            .resume_with_receipt(catalog, &inputs.generation, &inputs.params, tool_servers)
            .await?;
        match session_load_adoption::native_thread_activity(&response) {
            session_load_adoption::NativeThreadActivity::Idle => {}
            session_load_adoption::NativeThreadActivity::Active => {
                if let Some(drain) = drain {
                    drain.on_busy(session, &response);
                }
                return Err(SessionSetupError::Busy);
            }
            session_load_adoption::NativeThreadActivity::Invalid => {
                return Err(SessionSetupError::NativeThreadStatusUnavailable);
            }
        }
        session.persisted_effort = response
            .pointer("/thread/reasoningEffort")
            .or_else(|| response.get("reasoningEffort"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        session.settings_observation =
            observe_settings(&response, SettingsObservationSource::ThreadResume, None);
        if barrier.is_some_and(|barrier| !barrier.resolved_by_resume(&response)) {
            return Err(SessionSetupError::CancellationUnresolved);
        }
        let history = if crate::history_projection::history_replay_requested(&inputs.params) {
            crate::project_history(catalog, session.session_id(), &response)
                .map_err(|_| SessionSetupError::OutcomeUnknown)?
        } else {
            Vec::new()
        };
        Ok((session, history))
    }
    pub fn into_connection(self) -> (NativeProtocolConnection, Arc<NativePayloadSchemas>) {
        (self.connection, self.schemas)
    }
}

fn observe_settings(
    response: &Value,
    source: SettingsObservationSource,
    router_access: Option<RouterAccess>,
) -> SettingsObservation {
    let sandbox = response.get("sandbox").cloned();
    let approval_policy = response.get("approvalPolicy").cloned();
    let approvals_reviewer = response.get("approvalsReviewer").cloned();
    let permission_profile = response.get("activePermissionProfile").cloned();
    if sandbox.is_none()
        && approval_policy.is_none()
        && approvals_reviewer.is_none()
        && permission_profile.is_none()
    {
        // Without a recorded route the receipt must say access is inherited,
        // not that the native response withheld settings Router selected.
        return unavailable_settings(
            router_access.map_or(SettingsUnavailableReason::NoRecordedAccessRoute, |_| {
                SettingsUnavailableReason::NativeResponseOmittedSettings
            }),
        );
    }
    SettingsObservation::Observed {
        source,
        observed_at: chrono::Utc::now().to_rfc3339(),
        router_access,
        native_sandbox: sandbox,
        permission_profile,
        approval_policy: Box::new(approval_policy),
        approvals_reviewer: Box::new(approvals_reviewer),
    }
}

fn unavailable_settings(reason: SettingsUnavailableReason) -> SettingsObservation {
    SettingsObservation::Unavailable { reason }
}
