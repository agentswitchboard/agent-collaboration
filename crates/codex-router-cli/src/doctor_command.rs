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
    ExternalProviderLaunchBinding, HostCoordinationPaths, HostPortOverrides, HostedReadiness,
    OperatorFrame, OperatorRequest, ProviderConfigurationEntries, ProviderConfigurationEntry,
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
enrollment metadata, settings.jsonc, and configured provider binaries.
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
    pub provider: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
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
    let providers = inspect_providers(&entries, context.env_var("PATH"), router_root);
    LocalDoctorReport {
        version: env!("CARGO_PKG_VERSION"),
        router_root: root_report,
        host,
        enrollment,
        settings,
        providers,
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
            Ok(entries) => {
                let status = match entries.custom_error() {
                    None => SettingsStatus::Valid,
                    Some(reason) => SettingsStatus::Invalid {
                        message: reason.to_string(),
                    },
                };
                (status, entries)
            }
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
    let entries = read_provider_settings(router_root).map_err(|error| {
        format!("{error}. no custom agent can be read until the providers section is repaired")
    })?;
    resolve_host_ports(router_root, false, HostPortOverrides::default())
        .map_err(|error| error.to_string())?;
    Ok(entries)
}

fn inspect_providers(
    entries: &ProviderConfigurationEntries,
    path_env: Option<&str>,
    root: &Path,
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
    .chain(
        entries
            .custom_startups(root)
            .into_iter()
            .map(|(provider, startup)| {
                use codex_router_host::ExternalProviderStartup;
                let (enabled, executable, reason) = match startup {
                    Err(reason) => (false, None, Some(reason)),
                    Ok(None) => (false, None, Some("disabled in settings.jsonc".to_owned())),
                    Ok(Some(ExternalProviderStartup::Unavailable { reason, .. })) => {
                        (true, None, Some(String::from(reason)))
                    }
                    Ok(Some(ExternalProviderStartup::Launch(binding))) => {
                        (true, Some(binding.launch.executable), None)
                    }
                };
                let resolved = executable
                    .as_ref()
                    .and_then(|path| resolve_executable(path, path_env));
                let reason = reason.or_else(|| {
                    resolved
                        .is_none()
                        .then(|| "executable not found".to_owned())
                });
                ProviderBinaryReport {
                    provider,
                    reason,
                    configured: true,
                    enabled,
                    executable: executable
                        .map(|p| p.display().to_string())
                        .unwrap_or_default(),
                    found: resolved.is_some(),
                    resolved_path: resolved.map(|p| p.display().to_string()),
                    installed_version: None,
                    qualified_version: None,
                    version_status: None,
                    version_warning: None,
                }
            }),
    )
    .collect()
}

fn inspect_provider_entry(
    name: &'static str,
    provider: ProviderKind,
    entry: Option<&ProviderConfigurationEntry>,
    path_env: Option<&str>,
) -> ProviderBinaryReport {
    let executable = entry
        .and_then(|item| item.executable.clone())
        .unwrap_or_else(|| {
            PathBuf::from(ExternalProviderLaunchBinding::default_executable(provider))
        });
    let resolved_path = resolve_executable(&executable, path_env);
    let version = match (provider, &resolved_path) {
        (ProviderKind::ClaudeCode, Some(resolved)) => {
            Some(provider_version::inspect_claude_acp_version(resolved))
        }
        _ => None,
    };
    ProviderBinaryReport {
        provider: name.to_owned(),
        reason: None,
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
