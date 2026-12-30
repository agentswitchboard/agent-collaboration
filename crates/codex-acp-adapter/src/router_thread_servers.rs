//! The Router's tool servers for a thread of its own. Codex keeps none of them with the
//! thread, so they are given each time Codex loads it, not only when the thread is new.
use crate::{
    AcpSchemaCatalog, McpConfiguration, McpConfigurationError, SessionSetupError,
    session_creation::router_permission_profile::RouterSessionProfile,
};
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};

#[derive(Clone)]
pub struct RouterThreadGrant {
    pub access: collaboration_protocol::RouterAccess,
    pub working_directory: PathBuf,
    pub scratch_folder: PathBuf,
}

pub struct RouterThreadResumeConfig {
    pub permissions: Option<String>,
    pub config: Map<String, Value>,
}

/// Intentionally lacks Debug, as `McpConfiguration` does.
#[derive(Clone)]
pub struct RouterThreadServers {
    pub grant: Option<RouterThreadGrant>,
    /// The servers, as ACP describes a stdio server.
    pub servers: Vec<Value>,
    /// More about them than ACP can say, by name, in Codex's own form.
    pub settings: Map<String, Value>,
}

impl RouterThreadServers {
    pub async fn native_resume_config(
        &self,
        catalog: &mut AcpSchemaCatalog,
        cwd_override: Option<&Path>,
    ) -> Result<RouterThreadResumeConfig, SessionSetupError> {
        let mut config = self
            .native_config(catalog)
            .map_err(|_| SessionSetupError::InvalidParameters)?;
        let permissions = if let Some(grant) = &self.grant {
            let profile = RouterSessionProfile::for_session(
                grant.access,
                cwd_override.unwrap_or(&grant.working_directory),
                &grant.scratch_folder,
            )
            .await?;
            config.extend(profile.native_config());
            Some(profile.name().to_owned())
        } else {
            None
        };
        Ok(RouterThreadResumeConfig {
            permissions,
            config,
        })
    }

    /// The part of `config` with which Codex gives a thread these servers.
    pub fn native_config(
        &self,
        catalog: &mut AcpSchemaCatalog,
    ) -> Result<Map<String, Value>, McpConfigurationError> {
        let configuration = McpConfiguration::parse(catalog, &self.servers)?;
        Ok(match configuration.native_overrides(&self.settings) {
            Some(Value::Object(config)) => config,
            _ => Map::new(),
        })
    }
}
