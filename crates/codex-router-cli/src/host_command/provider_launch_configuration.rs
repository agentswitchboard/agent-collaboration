//! Merge owner-edited provider defaults with explicit Host flags for this start.
use super::HostCommandError;
use codex_router_host::{
    ExternalProviderLaunchBinding, ExternalProviderStartup, ProviderConfigurationEntry,
    load_or_create_provider_settings, router_settings_path,
};
use collaboration_protocol::ProviderKind;
use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
};

#[cfg(test)]
pub(super) fn configured_provider_startups(
    router_root: &Path,
    explicit_launches: &[ExternalProviderLaunchBinding],
) -> Result<Vec<ExternalProviderStartup>, HostCommandError> {
    configured_provider_inputs(router_root, explicit_launches).map(|(startups, _)| startups)
}

pub(super) fn configured_provider_inputs(
    router_root: &Path,
    explicit_launches: &[ExternalProviderLaunchBinding],
) -> Result<(Vec<ExternalProviderStartup>, bool), HostCommandError> {
    let configuration = load_or_create_provider_settings(router_root);
    match configuration {
        Ok(configuration) => {
            // The work roots sessions started in auto use (D1 R18), expanded
            // under this Host's home and system temp folder.
            let home = std::env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_default();
            let work_roots = configuration.work_roots(&home, &std::env::temp_dir());
            let mut startups = vec![
                configured_provider(
                    ProviderKind::ClaudeCode,
                    configuration.claude(),
                    explicit_launches,
                )?
                .with_work_roots(&work_roots),
                configured_provider(
                    ProviderKind::Cursor,
                    configuration.cursor(),
                    explicit_launches,
                )?
                .with_work_roots(&work_roots),
            ];
            // Antigravity is opt-in: its settings entry or its explicit flag
            // starts it; neither means no Antigravity endpoint at all.
            if let Some(mut startup) =
                opted_in_antigravity(configuration.antigravity(), explicit_launches)?
            {
                if let ExternalProviderStartup::Launch(binding) = &mut startup {
                    binding.antigravity_root = Some(router_root.to_path_buf());
                    binding.antigravity_shared_app_data_dir = home
                        .is_absolute()
                        .then(|| home.join(".gemini/antigravity-cli"));
                }
                startups.push(startup.with_work_roots(&work_roots));
            }
            Ok((startups, configuration.harness_accounts_v2()))
        }
        Err(error) => {
            let reason = error.to_string();
            let fix = format!(
                "correct the \"providers\" section of {} and restart the Host",
                router_settings_path(router_root).display()
            );
            let mut startups = vec![
                unavailable(ProviderKind::ClaudeCode, reason.clone(), fix.clone())?,
                unavailable(ProviderKind::Cursor, reason.clone(), fix.clone())?,
            ];
            // A broken section can't say whether Antigravity was opted in;
            // only an explicit flag for this start says it was.
            if explicit_launches
                .iter()
                .any(|binding| binding.provider() == ProviderKind::Antigravity)
            {
                startups.push(unavailable(ProviderKind::Antigravity, reason, fix)?);
            }
            Ok((startups, false))
        }
    }
}

/// The Antigravity startup when the owner opted in, by its settings entry
/// or by an explicit flag for this start.
fn opted_in_antigravity(
    entry: Option<&ProviderConfigurationEntry>,
    explicit_launches: &[ExternalProviderLaunchBinding],
) -> Result<Option<ExternalProviderStartup>, HostCommandError> {
    let explicit = explicit_launches
        .iter()
        .any(|binding| binding.provider() == ProviderKind::Antigravity);
    match entry {
        Some(entry) => {
            configured_provider(ProviderKind::Antigravity, entry, explicit_launches).map(Some)
        }
        None if explicit => configured_provider(
            ProviderKind::Antigravity,
            &ProviderConfigurationEntry {
                enabled: true,
                executable: None,
                arguments: vec!["acp".to_owned()],
                cache_warm: None,
                sdk_path: None,
            },
            explicit_launches,
        )
        .map(Some),
        None => Ok(None),
    }
}

/// Every launched agent can reach the Router's MCP endpoints over stdio
/// through `router_executable mcp-stdio-bridge`, the Host's own executable;
/// an agent whose hello advertises HTTP MCP still gets HTTP (D84).
pub(super) fn with_router_mcp_stdio_bridge(
    startups: Vec<ExternalProviderStartup>,
    router_executable: Option<PathBuf>,
) -> Vec<ExternalProviderStartup> {
    let Some(executable) = router_executable else {
        return startups;
    };
    startups
        .into_iter()
        .map(|startup| match startup {
            ExternalProviderStartup::Launch(mut binding) => {
                binding.mcp_stdio_bridge = Some(codex_router_host::McpStdioBridge {
                    executable: executable.clone(),
                    arguments: vec!["mcp-stdio-bridge".to_owned()],
                });
                ExternalProviderStartup::Launch(binding)
            }
            unavailable @ ExternalProviderStartup::Unavailable { .. } => unavailable,
        })
        .collect()
}

pub(super) const SDK_PATH_ENV: &str = "SWITCHBOARD_CLAUDE_SDK_PATH";

pub(super) fn claude_sdk_launch(
    path: &Path,
) -> Result<ExternalProviderLaunchBinding, HostCommandError> {
    let value = path
        .to_str()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            HostCommandError::RouterRoot("Claude SDK path must be a nonempty UTF-8 path".to_owned())
        })?;
    let mut binding = ExternalProviderLaunchBinding::claude(
        PathBuf::from(ExternalProviderLaunchBinding::default_executable(
            ProviderKind::ClaudeCode,
        )),
        Vec::new(),
    )
    .map_err(|reason| HostCommandError::RouterRoot(reason.to_owned()))?;
    binding
        .launch
        .environment
        .push((SDK_PATH_ENV.to_owned(), value.to_owned()));
    Ok(binding)
}

pub(crate) const RETIRED_CLAUDE_FIX: &str = "claude-agent-acp is retired; remove executable/arguments from providers.claude in settings.jsonc (or set sdkPath) and restart the Host";

pub(crate) fn is_legacy_claude_acp_compat(entry: &ProviderConfigurationEntry) -> bool {
    entry.sdk_path.is_none()
        && entry.arguments.is_empty()
        && entry.executable.as_deref().and_then(Path::file_name)
            == Some(OsStr::new("claude-agent-acp"))
}

pub(crate) fn retired_claude_launch(entry: &ProviderConfigurationEntry) -> bool {
    entry.sdk_path.is_none()
        && (entry.executable.is_some() || !entry.arguments.is_empty())
        && !is_legacy_claude_acp_compat(entry)
}

/// Doctor and foreground startup always use Node for Claude.
pub(crate) fn configured_executable(
    provider: ProviderKind,
    entry: Option<&ProviderConfigurationEntry>,
) -> PathBuf {
    if provider != ProviderKind::ClaudeCode
        && let Some(executable) = entry.and_then(|entry| entry.executable.as_ref())
    {
        return executable.clone();
    }
    PathBuf::from(ExternalProviderLaunchBinding::default_executable(provider))
}

fn configured_provider(
    provider: ProviderKind,
    entry: &ProviderConfigurationEntry,
    explicit_launches: &[ExternalProviderLaunchBinding],
) -> Result<ExternalProviderStartup, HostCommandError> {
    if let Some(explicit) = explicit_launches
        .iter()
        .find(|binding| binding.provider() == provider)
    {
        return Ok(ExternalProviderStartup::Launch(Box::new(
            with_entry_cache_warm(explicit.clone(), entry),
        )));
    }
    if !entry.enabled {
        return unavailable(
            provider,
            "disabled in settings.jsonc".to_owned(),
            "enable this provider in the \"providers\" section of settings.jsonc at the router root and restart the Host"
                .to_owned(),
        );
    }
    if provider == ProviderKind::ClaudeCode {
        if retired_claude_launch(entry) {
            return unavailable(
                provider,
                "Claude ACP launch settings have been retired".to_owned(),
                RETIRED_CLAUDE_FIX.to_owned(),
            );
        }
        if is_legacy_claude_acp_compat(entry) {
            tracing::warn!(
                executable = ?entry.executable,
                "Ignoring the retired claude-agent-acp executable in settings.jsonc. Launching Claude through the native Claude Agent SDK. Remove providers.claude.executable when convenient."
            );
        }
        if let Some(path) = entry.sdk_path.as_deref() {
            return Ok(ExternalProviderStartup::Launch(Box::new(
                with_entry_cache_warm(claude_sdk_launch(path)?, entry),
            )));
        }
    }
    let executable = configured_executable(provider, Some(entry));
    let binding = match ExternalProviderLaunchBinding::built_in(
        provider,
        executable,
        entry.arguments.clone(),
    ) {
        Ok(binding) => binding,
        // A settings entry that switches every check off leaves this agent
        // unavailable, saying why; the other agents still start.
        Err(reason) if reason == codex_router_host::FULL_ACCESS_LAUNCH_REFUSAL => {
            return unavailable(
                    provider,
                    reason.to_owned(),
                    "remove the dangerously-skip-permissions argument from this provider's \"arguments\" in the settings.jsonc providers section and restart the Host".to_owned(),
                );
        }
        Err(error) => return Err(HostCommandError::RouterRoot(error.to_owned())),
    };
    Ok(ExternalProviderStartup::Launch(Box::new(
        with_entry_cache_warm(binding, entry),
    )))
}

/// Carries the entry's cache-warm setting to the Host with the startup:
/// Claude's or Antigravity's setting or that provider's default, and
/// Cursor's only when its entry names one (Cursor is off by default).
fn with_entry_cache_warm(
    binding: ExternalProviderLaunchBinding,
    entry: &ProviderConfigurationEntry,
) -> ExternalProviderLaunchBinding {
    match binding.provider() {
        ProviderKind::ClaudeCode => binding.with_cache_warm(entry.effective_cache_warm()),
        ProviderKind::Antigravity => {
            binding.with_cache_warm(entry.effective_antigravity_cache_warm())
        }
        ProviderKind::Cursor => match entry.cache_warm {
            Some(setting) => binding.with_cache_warm(setting),
            None => binding,
        },
    }
}

fn unavailable(
    provider: ProviderKind,
    reason: String,
    fix: String,
) -> Result<ExternalProviderStartup, HostCommandError> {
    ExternalProviderStartup::unavailable(provider, reason, fix)
        .map_err(|error| HostCommandError::RouterRoot(error.to_owned()))
}

#[cfg(test)]
#[path = "provider_launch_configuration_test.rs"]
mod tests;
