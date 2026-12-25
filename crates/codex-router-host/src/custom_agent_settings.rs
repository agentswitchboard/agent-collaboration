//! Read and validate each providers.custom entry independently.
use crate::{
    ExternalProviderLaunchBinding, ExternalProviderStartup, LaunchProvider,
    built_in_provider_profile::built_in_provider_profile, provider_settings_section::RawAgent,
};
use acp_provider_adapters::CustomAcpExtras;
use collaboration_protocol::{CustomAgentId, CustomAgentName, HarnessKind, ProviderKind};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    path::{Path, PathBuf},
};

struct Entry {
    name: CustomAgentName,
    enabled: bool,
    executable: PathBuf,
    arguments: Vec<String>,
    environment: BTreeMap<String, String>,
    safe_modes: BTreeSet<String>,
    extras: CustomAcpExtras,
}

fn launch_environment(
    host: impl Iterator<Item = (OsString, OsString)>,
    overrides: BTreeMap<String, String>,
) -> Result<Vec<(String, String)>, String> {
    let mut env = BTreeMap::new();
    for (key, value) in host {
        let key = match key.into_string() {
            Ok(key) => key,
            Err(key) => {
                tracing::warn!(variable = ?key,"omitting Host variable with a non-UTF-8 name");
                continue;
            }
        };
        if overrides.contains_key(&key) || excluded(&key) {
            continue;
        }
        match value.into_string() {
            Ok(value) => {
                env.insert(key, value);
            }
            Err(_) => {
                tracing::warn!(variable = ?key,"omitting Host variable with a non-UTF-8 value")
            }
        }
    }
    for (key, value) in overrides {
        if key.is_empty() || key.contains(['=', '\0']) || value.contains('\0') || excluded(&key) {
            return Err(format!(
                "environment variable {key:?} is invalid or reserved"
            ));
        }
        env.insert(key, value);
    }
    Ok(env.into_iter().collect())
}

fn excluded(key: &str) -> bool {
    matches!(
        key,
        "CODEX_THREAD_ID"
            | "CLAUDE_CODE_SESSION_ID"
            | "CURSOR_CONVERSATION_ID"
            | "ANTIGRAVITY_CONVERSATION_ID"
            | "SWITCHBOARD_SESSION_ID"
            | "CODEX_ROUTER_HOST_INHERITED_LOCK"
    )
}

fn longest_id(root: &Path) -> usize {
    let sample = CustomAgentId::try_from("x".to_owned());
    let Ok(id) = sample else {
        return 0;
    };
    let path = crate::router_collaboration_directory(root)
        .join("router-sessions")
        .join(format!("{}.sock", id.endpoint_id()));
    104usize.saturating_sub(path.as_os_str().len())
}

impl RawAgent {
    fn parse(&self) -> Result<Entry, String> {
        // Serde can quote rejected values. Only field names and fixed expectations
        // may reach the endpoint list and doctor.
        let mut fields = self.0.as_object().ok_or("entry must be an object")?.clone();
        let mut required = |key: &str| {
            fields
                .remove(key)
                .ok_or_else(|| format!("missing field {key}"))
        };
        let name = serde_json::from_value::<String>(required("name")?)
            .map_err(|_| "name must be a string")?;
        let name = CustomAgentName::try_from(name).map_err(|reason| reason.to_string())?;
        let enabled = serde_json::from_value(required("enabled")?)
            .map_err(|_| "enabled must be a boolean")?;
        let executable = serde_json::from_value::<String>(required("executable")?)
            .map_err(|_| "executable must be a string")?;
        let arguments = serde_json::from_value(required("arguments")?)
            .map_err(|_| "arguments must be an array of strings")?;
        let mut environment = BTreeMap::new();
        if let Some(raw) = fields.remove("environment") {
            let serde_json::Value::Object(variables) = raw else {
                return Err("environment must map variable names to strings".into());
            };
            for (key, value) in variables {
                let serde_json::Value::String(value) = value else {
                    return Err(format!("environment variable {key:?} must be a string"));
                };
                environment.insert(key, value);
            }
        }
        let safe_modes = fields
            .remove("safeModes")
            .map(serde_json::from_value)
            .transpose()
            .map_err(|_| "safeModes must be an array of strings")?
            .unwrap_or_default();
        let extras = match fields.remove("extras") {
            None => CustomAcpExtras::default(),
            Some(value) if value.is_object() => serde_json::from_value(value).map_err(|_| {
                "extras must specify only steer (secondPrompt), compactCommand (a slash command) or toolSchemaPatterns (re2)"
            })?,
            Some(_) => return Err("extras must be an object".into()),
        };
        if let Some(key) = fields.keys().next() {
            return Err(format!("unknown field {key:?}"));
        }
        Ok(Entry {
            name,
            enabled,
            executable: PathBuf::from(executable),
            arguments,
            environment,
            safe_modes,
            extras,
        })
    }
}

impl Entry {
    fn name_error(&self, duplicates: usize) -> Option<&'static str> {
        let name = self.name.as_str();
        if HarnessKind::ALL
            .iter()
            .any(|k| k.name().eq_ignore_ascii_case(name))
            || ProviderKind::ALL.iter().any(|k| {
                built_in_provider_profile(*k)
                    .label
                    .eq_ignore_ascii_case(name)
            })
        {
            return Some("name is reserved by a built-in agent");
        }
        (duplicates > 1).then_some("name is used by another custom agent")
    }

    fn launch(self, id: CustomAgentId, root: &Path) -> Result<ExternalProviderStartup, String> {
        let name = self.name.as_str();
        let max = longest_id(root);
        if id.as_str().len() > max {
            return Err(format!(
                "id is too long for the socket path. Use at most {max} characters"
            ));
        }
        if self
            .safe_modes
            .iter()
            .any(|m| m == "auto" || m.trim().is_empty())
        {
            return Err("safeModes cannot contain auto or an empty mode".into());
        }
        if !self.executable.is_absolute()
            && self.executable.file_name() != Some(self.executable.as_os_str())
        {
            return Err("executable must be an absolute path or a program name".into());
        }
        for flag in ProviderKind::ALL
            .into_iter()
            .filter_map(|k| built_in_provider_profile(k).full_access_flag)
        {
            if self
                .arguments
                .iter()
                .any(|arg| crate::collaboration_runtime::names_launch_flag(arg, flag))
            {
                return Err(format!("arguments contain a full-access flag {flag}"));
            }
        }
        let environment = launch_environment(std::env::vars_os(), self.environment)?;
        let variable = |name: &str| {
            environment
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.as_str())
        };
        let executable = crate::provider_startup_composition::resolve_account_executable(
            &self.executable,
            variable("PATH").map(std::ffi::OsStr::new),
            variable("HOME").map(Path::new),
        )
        .ok_or("executable not found on PATH or in the local bin directory")?;
        let launch = crate::ExternalProviderLaunch {
            executable,
            arguments: self.arguments,
            environment,
            env_policy: acp_client_runtime::LaunchEnvPolicy::ClearAndAllowlist,
            persistence_target: acp_client_runtime::ProviderPersistenceTarget::Unspecified,
        };
        Ok(ExternalProviderStartup::Launch(
            ExternalProviderLaunchBinding {
                #[cfg(any(test, feature = "test-support"))]
                fixture_principal: None,
                antigravity_root: None,
                endpoint_id: id
                    .endpoint_id()
                    .try_into()
                    .map_err(|_| "invalid custom endpoint")?,
                label: name.to_owned().try_into().map_err(|_| "invalid name")?,
                provider: LaunchProvider::Custom {
                    id,
                    name: self.name,
                    safe_modes: self.safe_modes,
                    extras: self.extras,
                },
                launch,
                cache_warm: None,
                work_roots: Vec::new(),
                mcp_stdio_bridge: None,
            },
        ))
    }
}

type CustomStartup = Result<Option<ExternalProviderStartup>, String>;

impl crate::ProviderConfigurationEntries {
    /// Invalid ids have no endpoint. Disabled entries are omitted from publication.
    #[must_use]
    pub fn custom_startups(&self, root: &Path) -> Vec<(String, CustomStartup)> {
        let mut counts = BTreeMap::new();
        let mut parsed = Vec::new();
        let crate::provider_settings_section::CustomEntries::Agents(entries) = &self.custom else {
            return Vec::new();
        };
        for (key, raw) in entries {
            let id = key.parse::<CustomAgentId>();
            let entry = raw.parse();
            if id.is_ok()
                && let Ok(entry) = &entry
                && entry.enabled
            {
                *counts
                    .entry(entry.name.as_str().to_lowercase())
                    .or_insert(0usize) += 1;
            }
            parsed.push((key, id, entry));
        }
        parsed
            .into_iter()
            .map(|(key, id, entry)| {
                let result = id.map_err(|err| err.to_string()).and_then(|id| {
                    if entry.as_ref().is_ok_and(|e| !e.enabled) {
                        return Ok(None);
                    }
                    let entry = entry.and_then(|entry| {
                        let count = counts
                            .get(&entry.name.as_str().to_lowercase())
                            .copied()
                            .unwrap_or_default();
                        if let Some(reason) = entry.name_error(count) {
                            return Err(reason.to_owned());
                        }
                        Ok(entry)
                    });
                    let fallback = entry
                        .as_ref()
                        .map_or(key.as_str(), |entry| entry.name.as_str())
                        .to_owned();
                    match entry.and_then(|entry| entry.launch(id.clone(), root)) {
                        Ok(start) => Ok(Some(start)),
                        Err(reason) => Ok(Some(ExternalProviderStartup::Unavailable {
                            provider: LaunchProvider::Custom {
                                id,
                                name: fallback
                                    .parse::<CustomAgentName>()
                                    .map_err(|e| e.to_string())?,
                                safe_modes: BTreeSet::new(),
                                extras: Default::default(),
                            },
                            reason: reason
                                .try_into()
                                .map_err(|_| "invalid custom settings diagnostic")?,
                            fix: "correct providers.custom in settings.jsonc and restart the Host"
                                .to_owned()
                                .try_into()
                                .map_err(|_| "invalid settings fix")?,
                        })),
                    }
                });
                (key.clone(), result)
            })
            .collect()
    }
}

#[cfg(test)]
#[path = "custom_agent_settings_test.rs"]
mod tests;
