//! Local read-only diagnostics for `codex-router doctor`.

use std::{
    ffi::OsString,
    fs,
    io::Write,
    path::{Path, PathBuf},
    time::Duration,
};

use clap::Parser;
use codex_router_host::{
    HostCoordinationPaths, HostPortOverrides, HostedReadiness, OperatorFrame, OperatorRequest,
    ProviderConfigurationEntries, ProviderConfigurationEntry, RexPanesReport,
    read_provider_settings, resolve_host_ports, router_settings_path,
};
use collaboration_protocol::ProviderKind;
use serde::Serialize;

use crate::{
    CliContext,
    host_command::operator_client::{self, OperatorClientError},
};

#[derive(Debug, thiserror::Error)]
pub enum DoctorCommandError {
    #[error("failed to render doctor report as JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("failed to write doctor output: {0}")]
    Stdout(#[from] std::io::Error),
}

#[path = "doctor_command_render.rs"]
mod render;

#[path = "doctor_command_provider_version.rs"]
mod provider_version;
pub(crate) use provider_version::ProviderVersionStatus;

const DOCTOR_HOST_STATUS_DEADLINE: Duration = Duration::from_secs(5);

pub(crate) const DOCTOR_HELP: &str = "\
Usage: codex-router doctor [--router-root <path>] [--json]

Diagnose local Router setup: version, router root permissions, Host status,
enrollment metadata, settings.jsonc, configured providers, Node and Claude SDK
prerequisites, and the chats that run in Rex.
";

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct DoctorCommand {
    pub router_root: Option<PathBuf>,
    pub json: bool,
}

#[derive(Parser)]
#[command(name = "doctor", disable_help_subcommand = true)]
struct DoctorOptions {
    #[arg(long, value_name = "PATH")]
    router_root: Option<PathBuf>,
    #[arg(long)]
    json: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum DoctorParseOutcome {
    Run(DoctorCommand),
    Help,
}

impl DoctorCommand {
    pub(crate) fn parse(arguments: Vec<OsString>) -> Result<DoctorParseOutcome, String> {
        let mut argv = vec![OsString::from("doctor")];
        argv.extend(arguments);
        match DoctorOptions::try_parse_from(argv) {
            Ok(parsed) => Ok(DoctorParseOutcome::Run(Self {
                router_root: parsed.router_root,
                json: parsed.json,
            })),
            Err(error) if error.kind() == clap::error::ErrorKind::DisplayHelp => {
                Ok(DoctorParseOutcome::Help)
            }
            Err(error) => Err(error.to_string()),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct LocalDoctorReport {
    pub version: &'static str,
    pub router_root: RouterRootReport,
    pub host: HostDoctorReport,
    pub enrollment: EnrollmentDoctorReport,
    pub settings: SettingsDoctorReport,
    pub providers: Vec<ProviderBinaryReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub claude_sdk: Option<ClaudeSdkReport>,
    pub rex: RexDoctorReport,
    pub agent_skills: AgentSkillDoctorReport,
}

/// The skills that come with the Router, in the person's own programs.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(untagged)]
pub(crate) enum AgentSkillDoctorReport {
    Looked {
        /// `null` when it cannot be read.
        enabled: Option<bool>,
        skills: Vec<switchboard_agent_skill::SkillReport>,
    },
    CannotLook {
        problem: &'static str,
    },
}

/// The chats in Rex, as the running Host knows them.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub(crate) enum RexDoctorReport {
    Listed(RexPanesReport),
    Unknown { message: String },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct RouterRootReport {
    pub path: String,
    pub exists: bool,
    pub is_directory: bool,
    pub permissions_octal: Option<String>,
    pub private_permissions: Option<bool>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub(crate) enum HostDoctorReport {
    Running {
        readiness: String,
        router_port: Option<u16>,
        mcp_port: Option<u16>,
        tailscale_https_port: Option<u16>,
        message: String,
    },
    NotRunning,
    Error {
        message: String,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub(crate) enum EnrollmentDoctorReport {
    #[cfg(unix)]
    Enrolled {
        machine_id: String,
        organization_id: String,
        sign_in: String,
    },
    #[cfg(unix)]
    NotEnrolled { machine_id: Option<String> },
    #[cfg(unix)]
    Ended {
        machine_id: String,
        organization_id: String,
    },
    #[cfg(unix)]
    Error { message: String },
    #[cfg(not(unix))]
    Unsupported,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct SettingsDoctorReport {
    pub path: String,
    pub exists: bool,
    pub status: SettingsStatus,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub(crate) enum SettingsStatus {
    Valid,
    Absent,
    Invalid { message: String },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct ProviderBinaryReport {
    pub provider: &'static str,
    pub configured: bool,
    pub enabled: bool,
    pub executable: String,
    pub found: bool,
    pub resolved_path: Option<String>,
    /// The installed adapter package release, when one is readable (Claude only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub installed_version: Option<String>,
    /// The adapter release this Router qualifies (Claude only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub qualified_version: Option<&'static str>,
    /// The installed release against the qualified one, for a found Claude adapter.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version_status: Option<ProviderVersionStatus>,
    /// What to do about an unqualified adapter, with the command that pins it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version_warning: Option<String>,
}

pub(crate) async fn run_doctor_command(
    router_root: &Path,
    json: bool,
    context: &CliContext,
    stdout: &mut impl Write,
) -> Result<(), DoctorCommandError> {
    let report = collect_doctor_report(router_root, context).await;
    if json {
        serde_json::to_writer_pretty(&mut *stdout, &report)?;
        writeln!(stdout)?;
    } else {
        render::write_text_report(stdout, &report)?;
    }
    stdout.flush()?;
    Ok(())
}

pub(crate) async fn collect_doctor_report(
    router_root: &Path,
    context: &CliContext,
) -> LocalDoctorReport {
    let root_report = inspect_router_root(router_root);
    let host = inspect_host_status(router_root).await;
    let enrollment = inspect_enrollment(router_root).await;
    let (settings, entries) = inspect_settings(router_root);
    let providers = inspect_providers(&entries, context.env_var("PATH"));
    let claude_sdk = inspect_claude_sdk(entries.claude(), context).await;
    let rex = inspect_rex_panes(router_root).await;
    LocalDoctorReport {
        version: env!("CARGO_PKG_VERSION"),
        router_root: root_report,
        host,
        enrollment,
        settings,
        providers,
        claude_sdk,
        rex,
        agent_skills: inspect_agent_skills(router_root, context),
    }
}

fn inspect_agent_skills(router_root: &Path, context: &CliContext) -> AgentSkillDoctorReport {
    let Some(home) = context.env_var("HOME").map(PathBuf::from) else {
        return AgentSkillDoctorReport::CannotLook {
            problem: "cannot look: HOME is not set",
        };
    };
    let skills = switchboard_agent_skill::AgentSkills::new(home, router_root.to_owned());
    AgentSkillDoctorReport::Looked {
        enabled: switchboard_agent_skill::is_enabled(router_root).ok(),
        skills: skills.status(),
    }
}

fn inspect_router_root(router_root: &Path) -> RouterRootReport {
    let path = router_root.display().to_string();
    let Ok(metadata) = fs::symlink_metadata(router_root) else {
        return RouterRootReport {
            path,
            exists: false,
            is_directory: false,
            permissions_octal: None,
            private_permissions: None,
        };
    };
    #[cfg(unix)]
    let (permissions_octal, private_permissions) = {
        use std::os::unix::fs::PermissionsExt;
        let mode = metadata.permissions().mode() & 0o777;
        (Some(format!("{mode:04o}")), Some(mode & 0o077 == 0))
    };
    #[cfg(not(unix))]
    let (permissions_octal, private_permissions) = (None, None);
    RouterRootReport {
        path,
        exists: true,
        is_directory: metadata.is_dir(),
        permissions_octal,
        private_permissions,
    }
}

async fn inspect_host_status(router_root: &Path) -> HostDoctorReport {
    let paths = HostCoordinationPaths::for_router_root(router_root);
    let frames = operator_client::send_operator_request_streaming(
        paths.operator_socket(),
        OperatorRequest::Status,
        DOCTOR_HOST_STATUS_DEADLINE,
        |_| {},
    )
    .await;
    match frames {
        Ok(frames) => match frames.last() {
            Some(OperatorFrame::Terminal(reply)) => {
                let snapshot = reply.snapshot();
                let ports = snapshot.port_selection();
                let readiness = match snapshot.hosted_readiness() {
                    HostedReadiness::Ready => "ready",
                    HostedReadiness::LocalReadyRemoteDegraded => "local_ready_remote_degraded",
                    HostedReadiness::Unavailable => "unavailable",
                };
                HostDoctorReport::Running {
                    readiness: readiness.to_owned(),
                    router_port: ports.map(|selection| selection.router.port),
                    mcp_port: ports.map(|selection| selection.mcp.port),
                    tailscale_https_port: ports.map(|selection| selection.tailscale_https.port),
                    message: reply.message().to_owned(),
                }
            }
            _ => HostDoctorReport::Error {
                message: OperatorClientError::MissingTerminal.to_string(),
            },
        },
        Err(OperatorClientError::HostNotRunning) => HostDoctorReport::NotRunning,
        Err(error) => HostDoctorReport::Error {
            message: error.to_string(),
        },
    }
}

async fn inspect_rex_panes(router_root: &Path) -> RexDoctorReport {
    let paths = HostCoordinationPaths::for_router_root(router_root);
    let frames = operator_client::send_operator_request_streaming(
        paths.operator_socket(),
        OperatorRequest::RexPanes,
        DOCTOR_HOST_STATUS_DEADLINE,
        |_| {},
    )
    .await;
    let message = match frames.as_deref() {
        Ok([.., OperatorFrame::Terminal(reply)]) => match reply.rex_panes() {
            Some(panes) => return RexDoctorReport::Listed(panes.clone()),
            None => reply.message().to_owned(),
        },
        Ok(_) => OperatorClientError::MissingTerminal.to_string(),
        Err(OperatorClientError::HostNotRunning) => "the Host does not run".to_owned(),
        Err(error) => error.to_string(),
    };
    RexDoctorReport::Unknown { message }
}

#[cfg(unix)]
async fn inspect_enrollment(router_root: &Path) -> EnrollmentDoctorReport {
    use switchboard_machine_enrollment::EnrollmentMetadata;
    use switchboard_machine_enrollment_store::{
        MachineEnrollmentStatus, read_machine_enrollment_status_in_directory,
    };

    match read_machine_enrollment_status_in_directory(router_root).await {
        Ok(MachineEnrollmentStatus::DatabaseAbsent | MachineEnrollmentStatus::MachineAbsent) => {
            EnrollmentDoctorReport::NotEnrolled { machine_id: None }
        }
        Ok(MachineEnrollmentStatus::Present {
            machine_id,
            metadata,
        }) => match metadata {
            EnrollmentMetadata::Empty => EnrollmentDoctorReport::NotEnrolled {
                machine_id: Some(machine_id.to_string()),
            },
            EnrollmentMetadata::Active {
                key, deployment, ..
            } => EnrollmentDoctorReport::Enrolled {
                machine_id: machine_id.to_string(),
                organization_id: key.organization_id.to_string(),
                sign_in: deployment.origin().to_string(),
            },
            EnrollmentMetadata::Ended { key, .. } => EnrollmentDoctorReport::Ended {
                machine_id: machine_id.to_string(),
                organization_id: key.organization_id.to_string(),
            },
        },
        Err(error) => EnrollmentDoctorReport::Error {
            message: error.to_string(),
        },
    }
}

#[cfg(not(unix))]
async fn inspect_enrollment(_router_root: &Path) -> EnrollmentDoctorReport {
    std::future::ready(EnrollmentDoctorReport::Unsupported).await
}

fn inspect_settings(router_root: &Path) -> (SettingsDoctorReport, ProviderConfigurationEntries) {
    let path = router_settings_path(router_root);
    let exists = path.exists();
    let (status, entries) = if !exists {
        (
            SettingsStatus::Absent,
            ProviderConfigurationEntries::default(),
        )
    } else {
        match load_settings_entries(router_root) {
            Ok(entries) => (SettingsStatus::Valid, entries),
            Err(message) => (
                SettingsStatus::Invalid { message },
                ProviderConfigurationEntries::default(),
            ),
        }
    };
    (
        SettingsDoctorReport {
            path: path.display().to_string(),
            exists,
            status,
        },
        entries,
    )
}

fn load_settings_entries(router_root: &Path) -> Result<ProviderConfigurationEntries, String> {
    let entries = read_provider_settings(router_root).map_err(|error| error.to_string())?;
    resolve_host_ports(router_root, false, HostPortOverrides::default())
        .map_err(|error| error.to_string())?;
    Ok(entries)
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct ClaudeSdkReport {
    pub global_claude: Option<PathBuf>,
    pub node_version: Option<String>,
    pub installed_version: Option<String>,
    pub sdk_path: Option<PathBuf>,
    pub warning: Option<String>,
}

fn uses_claude_sdk(entry: &ProviderConfigurationEntry) -> bool {
    entry.sdk_path.is_some()
        || (entry
            .executable
            .as_deref()
            .is_none_or(|path| path == Path::new("node"))
            && entry.arguments.is_empty())
}

async fn inspect_claude_sdk(
    entry: &ProviderConfigurationEntry,
    context: &CliContext,
) -> Option<ClaudeSdkReport> {
    if !uses_claude_sdk(entry) {
        return None;
    }
    let path = context.env_var("PATH");
    let global_claude = codex_router_host::resolve_bound_claude_executable(&[(
        "PATH".to_owned(),
        path.unwrap_or_default().to_owned(),
    )]);
    let mut report = ClaudeSdkReport {
        global_claude,
        node_version: None,
        installed_version: None,
        sdk_path: None,
        warning: None,
    };
    let sdk_path = entry.sdk_path.clone().or_else(|| {
        context
            .env_var("SWITCHBOARD_CLAUDE_SDK_PATH")
            .map(PathBuf::from)
    });
    let executable =
        crate::host_command::configured_executable(ProviderKind::ClaudeCode, Some(entry));
    let installation = match resolve_executable(&executable, path) {
        Some(node) => {
            codex_router_host::inspect_claude_sdk_installation(
                node,
                sdk_path,
                std::sync::Arc::new(router_clock::SystemRuntimeClock::new()),
            )
            .await
        }
        None => Err(codex_router_host::ClaudeSdkInspectionError::NodeUnavailable),
    };
    match installation {
        Ok(found) => {
            report.node_version = Some(found.node_version.to_string());
            report.installed_version = Some(found.version.to_string());
            report.sdk_path = Some(found.launch.sdk);
            report.warning = found.warning.map(str::to_owned);
        }
        Err(error) => {
            report.warning = Some(format!(
                "{error}. Check Node >= 22 and install the SDK with pnpm add -g @anthropic-ai/claude-agent-sdk@0.3.341"
            ));
        }
    }
    Some(report)
}

fn inspect_providers(
    entries: &ProviderConfigurationEntries,
    path_env: Option<&str>,
) -> Vec<ProviderBinaryReport> {
    [
        ("claude", ProviderKind::ClaudeCode, Some(entries.claude())),
        ("cursor", ProviderKind::Cursor, Some(entries.cursor())),
        (
            "antigravity",
            ProviderKind::Antigravity,
            entries.antigravity(),
        ),
    ]
    .into_iter()
    .map(|(name, provider, entry)| inspect_provider_entry(name, provider, entry, path_env))
    .collect()
}

fn inspect_provider_entry(
    name: &'static str,
    provider: ProviderKind,
    entry: Option<&ProviderConfigurationEntry>,
    path_env: Option<&str>,
) -> ProviderBinaryReport {
    let native = provider == ProviderKind::ClaudeCode && entry.is_some_and(uses_claude_sdk);
    let executable = crate::host_command::configured_executable(provider, entry);
    let resolved_path = resolve_executable(&executable, path_env);
    let version = match (provider, &resolved_path) {
        (ProviderKind::ClaudeCode, Some(resolved)) if !native => {
            Some(provider_version::inspect_claude_acp_version(resolved))
        }
        _ => None,
    };
    ProviderBinaryReport {
        provider: name,
        configured: entry.is_some(),
        enabled: entry.is_some_and(|item| item.enabled),
        executable: executable.display().to_string(),
        found: resolved_path.is_some(),
        resolved_path: resolved_path.map(|path| path.display().to_string()),
        installed_version: version
            .as_ref()
            .and_then(|report| report.installed_version.clone()),
        qualified_version: version.as_ref().map(|report| report.qualified_version),
        version_status: version.as_ref().map(|report| report.status),
        version_warning: version.and_then(|report| report.warning),
    }
}

fn resolve_executable(executable: &Path, path_env: Option<&str>) -> Option<PathBuf> {
    if executable.components().count() > 1 || executable.is_absolute() {
        return is_executable_file(executable).then(|| executable.to_path_buf());
    }
    std::env::split_paths(path_env?)
        .map(|directory| directory.join(executable))
        .find(|candidate| is_executable_file(candidate))
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(metadata) = fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        metadata.is_file()
    }
}

#[cfg(test)]
#[path = "doctor_command_test.rs"]
mod tests;
