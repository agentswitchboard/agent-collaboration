//! Attach held or persisted Codex sessions while preserving the original binding evidence.
use super::{
    AcpSchemaCatalog, AcpSessionBinding, CodexGeneration, McpConfiguration, NativeOperation,
    RouterSessionProfile, SessionSetupError, Value, json, map_thread_failure, normalized_directory,
};

impl AcpSessionBinding {
    pub(crate) fn restore_grant(
        &mut self,
        servers: Option<&crate::RouterThreadServers>,
        scopes: &std::sync::Arc<dyn crate::ScratchScopeRegister>,
    ) {
        if self.created_profile.is_none()
            && let Some(grant) = servers.and_then(|servers| servers.grant.as_ref())
        {
            self.requested_access = Some(super::access_name(grant.access).to_owned());
            self.created_profile = Some(super::CreatedSessionProfile {
                access: grant.access,
                scratch_lease: crate::ScratchScopeLease::open(scopes, &grant.scratch_folder),
            });
        }
    }

    pub async fn adopt_unmaterialized(
        &self,
        catalog: &mut AcpSchemaCatalog,
        generation: &CodexGeneration,
        params: &Value,
    ) -> Result<(), SessionSetupError> {
        if !self.is_unmaterialized()
            || !catalog
                .validate("LoadSessionRequest", params)
                .map_err(|_| SessionSetupError::SchemaUnavailable)?
        {
            return Err(SessionSetupError::InvalidParameters);
        }
        let session_id = params
            .get("sessionId")
            .and_then(Value::as_str)
            .ok_or(SessionSetupError::InvalidParameters)?;
        let cwd = params
            .get("cwd")
            .and_then(Value::as_str)
            .ok_or(SessionSetupError::InvalidParameters)?;
        let servers = params
            .get("mcpServers")
            .and_then(Value::as_array)
            .ok_or(SessionSetupError::InvalidParameters)?;
        let configuration = McpConfiguration::parse(catalog, servers)
            .map_err(|_| SessionSetupError::InvalidParameters)?;
        if !self.accepts_configuration(generation, session_id, &configuration)
            || normalized_directory(cwd).await? != self.working_directory
        {
            return Err(SessionSetupError::ConfigurationMismatch);
        }
        Ok(())
    }
    /// Reattaches only this known session. Successful resume never mints new configuration evidence.
    /// Caller must project historical updates before returning ACP LoadSessionResponse.
    /// `tool_servers` is for a thread of the Router: Codex does not remember them.
    pub async fn resume_with_receipt(
        &mut self,
        catalog: &mut AcpSchemaCatalog,
        generation: &CodexGeneration,
        params: &Value,
        tool_servers: Option<&crate::RouterThreadServers>,
    ) -> Result<Value, SessionSetupError> {
        if !catalog
            .validate("LoadSessionRequest", params)
            .map_err(|_| SessionSetupError::SchemaUnavailable)?
        {
            return Err(SessionSetupError::InvalidParameters);
        }
        let session_id = params
            .get("sessionId")
            .and_then(Value::as_str)
            .ok_or(SessionSetupError::InvalidParameters)?;
        let requested_cwd = normalized_directory(
            params
                .get("cwd")
                .and_then(Value::as_str)
                .ok_or(SessionSetupError::InvalidParameters)?,
        )
        .await?;
        let servers = params
            .get("mcpServers")
            .and_then(Value::as_array)
            .ok_or(SessionSetupError::InvalidParameters)?;
        let configuration = McpConfiguration::parse(catalog, servers)
            .map_err(|_| SessionSetupError::InvalidParameters)?;
        if !self.accepts_configuration(generation, session_id, &configuration) {
            return Err(SessionSetupError::ConfigurationMismatch);
        }
        if let Some(grant) = tool_servers.and_then(|servers| servers.grant.as_ref())
            && normalized_directory(
                grant
                    .working_directory
                    .to_str()
                    .ok_or(SessionSetupError::InvalidParameters)?,
            )
            .await?
                != requested_cwd
        {
            return Err(SessionSetupError::ConfigurationMismatch);
        }
        let profile = match self.created_profile.as_ref() {
            Some(created) => Some(
                RouterSessionProfile::for_session(
                    created.access,
                    &requested_cwd,
                    created.scratch_lease.scope_folder(),
                )
                .await?,
            ),
            None => None,
        };
        let servers = tool_servers
            .map(|servers| servers.native_config(catalog))
            .transpose()
            .map_err(|_| SessionSetupError::InvalidParameters)?
            .unwrap_or_default();
        let result = self
            .connection
            .request_validated(
                &self.schemas,
                NativeOperation::ResumeThread,
                resume_parameters(session_id, profile.as_ref(), servers),
            )
            .await;
        let result = result.map_err(|error| map_thread_failure(error, &mut self.connection))?;
        let thread = result
            .get("thread")
            .ok_or(SessionSetupError::OutcomeUnknown)?;
        if thread.get("id").and_then(Value::as_str) != Some(session_id) {
            return Err(SessionSetupError::OutcomeUnknown);
        }
        for cwd in [result.get("cwd"), thread.get("cwd")] {
            let effective = cwd
                .and_then(Value::as_str)
                .ok_or(SessionSetupError::OutcomeUnknown)?;
            if normalized_directory(effective).await? != requested_cwd {
                return Err(SessionSetupError::ConfigurationMismatch);
            }
        }
        self.settings_observation = super::observe_settings(
            &result,
            super::SettingsObservationSource::ThreadResume,
            self.created_profile.as_ref().map(|created| created.access),
        );
        self.permission_differences = profile
            .as_ref()
            .map_or_else(Vec::new, |profile| profile.observed_differences(&result));
        Ok(result)
    }
    /// Empty load configuration adds nothing; a nonempty load must match fresh-new evidence.
    #[must_use]
    pub fn accepts_configuration(
        &self,
        generation: &CodexGeneration,
        session_id: &str,
        configuration: &McpConfiguration,
    ) -> bool {
        self.generation == *generation
            && self.session_id == session_id
            && (configuration.is_empty() || self.configuration.as_ref() == Some(configuration))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NativeThreadActivity {
    Idle,
    Active,
    Invalid,
}

pub(crate) fn native_thread_activity(resume_response: &Value) -> NativeThreadActivity {
    let Some(thread) = resume_response.get("thread") else {
        return NativeThreadActivity::Invalid;
    };
    let Some(status) = thread.pointer("/status/type").and_then(Value::as_str) else {
        return NativeThreadActivity::Invalid;
    };
    match status {
        "active" => NativeThreadActivity::Active,
        "idle" => {
            let has_active_turn =
                thread
                    .get("turns")
                    .and_then(Value::as_array)
                    .is_some_and(|turns| {
                        turns.iter().any(|turn| {
                            turn.get("status").and_then(Value::as_str) == Some("inProgress")
                        })
                    });
            if has_active_turn {
                NativeThreadActivity::Active
            } else {
                NativeThreadActivity::Idle
            }
        }
        "notLoaded" | "systemError" => NativeThreadActivity::Invalid,
        _ => NativeThreadActivity::Invalid,
    }
}

/// `config` holds what the thread is given again. A thread that is still loaded keeps what it
/// has: Codex reads none of it then.
fn resume_parameters(
    session_id: &str,
    profile: Option<&RouterSessionProfile>,
    mut config: serde_json::Map<String, Value>,
) -> Value {
    let mut parameters = serde_json::Map::from_iter([("threadId".to_owned(), json!(session_id))]);
    if let Some(profile) = profile {
        codex_native_integration::set_router_approvals_reviewer(&mut parameters);
        parameters.insert("permissions".to_owned(), json!(profile.name()));
        config.extend(profile.native_config());
    }
    if !config.is_empty() {
        parameters.insert("config".to_owned(), Value::Object(config));
    }
    Value::Object(parameters)
}

#[cfg(test)]
mod activity_tests {
    use super::{NativeThreadActivity, native_thread_activity};
    use serde_json::json;

    #[test]
    fn active_resume_state_blocks_session_attachment() {
        assert_eq!(
            native_thread_activity(&json!({"thread":{"status":{"type":"active"},"turns":[]}})),
            NativeThreadActivity::Active
        );
        assert_eq!(
            native_thread_activity(
                &json!({"thread":{"status":{"type":"idle"},"turns":[{"status":"inProgress"}]}})
            ),
            NativeThreadActivity::Active
        );
        assert_eq!(
            native_thread_activity(
                &json!({"thread":{"status":{"type":"idle"},"turns":[{"status":"completed"}]}})
            ),
            NativeThreadActivity::Idle
        );
        assert_eq!(
            native_thread_activity(&json!({"thread":{"turns":[]}})),
            NativeThreadActivity::Invalid
        );
        assert_eq!(
            native_thread_activity(
                &json!({"thread":{"status":{"type":"future-state"},"turns":[]}})
            ),
            NativeThreadActivity::Invalid
        );
    }
}
