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
    /// Keep the user's narrower tool restrictions when making this thread's servers mandatory.
    pub fn with_bearer(
        servers: &[acp_client_runtime::McpHttpServer],
        bearer: &str,
        mut settings: Map<String, Value>,
    ) -> Self {
        for server in servers {
            let own = settings
                .entry(server.name.clone())
                .or_insert_with(|| serde_json::json!({}));
            if let Some(own) = own.as_object_mut() {
                own.insert("required".into(), Value::Bool(true));
                own.entry("default_tools_approval_mode")
                    .or_insert_with(|| Value::String("approve".into()));
            }
        }
        Self {
            grant: None,
            servers: servers.iter().map(|s| s.codex_http(bearer)).collect(),
            settings,
        }
    }

    /// A legacy record without a scratch folder keeps its access profile but supplies no TMPDIR.
    pub async fn native_launch_config(
        mut self,
        access: collaboration_protocol::RouterAccess,
        cwd: &Path,
        scratch: Option<&Path>,
        roots: &[PathBuf],
    ) -> Result<Map<String, Value>, SessionSetupError> {
        self.grant = scratch.map(|folder| RouterThreadGrant {
            access,
            working_directory: cwd.into(),
            scratch_folder: folder.into(),
        });
        let mut catalog =
            AcpSchemaCatalog::load().map_err(|_| SessionSetupError::SchemaUnavailable)?;
        let mut launch = self.native_resume_config(&mut catalog, None).await?;
        if scratch.is_none() {
            let profile = RouterSessionProfile::without_scratch(access, cwd).await?;
            launch.config.extend(profile.native_config());
        }
        if access == collaboration_protocol::RouterAccess::WorkspaceWrite && !roots.is_empty() {
            let name = launch
                .config
                .get("default_permissions")
                .and_then(Value::as_str)
                .ok_or(SessionSetupError::InvalidParameters)?;
            let filesystem = launch
                .config
                .get_mut(&format!("permissions.{name}.filesystem"))
                .and_then(Value::as_object_mut)
                .ok_or(SessionSetupError::InvalidParameters)?;
            for path in roots {
                let root = path
                    .to_str()
                    .filter(|_| path.is_absolute())
                    .ok_or(SessionSetupError::InvalidParameters)?;
                filesystem
                    .entry(root)
                    .or_insert_with(|| Value::String("write".into()));
            }
        }
        Ok(launch.config)
    }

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
