//! Native AGY subprocess boundary. Authentication and usage output stay private.
use acp_client_runtime::{ExternalProviderLaunch, LaunchEnvPolicy, ProviderPersistenceTarget};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    ffi::OsStr,
    fs::{self, DirBuilder, OpenOptions},
    future::Future,
    io::{self, Write},
    path::{Component, Path, PathBuf},
    pin::Pin,
    process::{Command, Stdio},
};

#[derive(Debug, Clone, Copy, thiserror::Error)]
#[error("Antigravity status or usage unavailable")]
pub struct ProbeUnavailable;

pub type Probe<'a, T> = Pin<Box<dyn Future<Output = Result<T, ProbeUnavailable>> + Send + 'a>>;
pub trait AntigravityCliPort: Send + Sync {
    fn status<'a>(&'a self, home: &'a Path) -> Probe<'a, Option<String>>;
    fn usage<'a>(&'a self, home: &'a Path) -> Probe<'a, Usage>;
}

#[derive(Debug, Deserialize)]
pub struct UsageBucket {
    pub id: String,
    pub window: String,
    pub remaining_fraction: f64,
    pub reset_time: Option<DateTime<Utc>>,
    #[serde(default)]
    pub disabled: bool,
}
pub struct Usage {
    pub gemini: Option<Vec<UsageBucket>>,
    pub third_party: Option<Vec<UsageBucket>>,
}

fn parse_status(text: &str) -> Result<Option<String>, ProbeUnavailable> {
    match text.trim() {
        "Error: not signed in" | "not signed in" => Ok(None),
        line => {
            let line = line.strip_suffix('.').unwrap_or(line);
            line.strip_prefix("Signed in as ")
                .and_then(|v| v.strip_suffix(" (Google OAuth)"))
                .filter(|id| !id.is_empty() && !id.chars().any(char::is_whitespace))
                .map(|id| Some(id.to_owned()))
                .ok_or(ProbeUnavailable)
        }
    }
}

fn parse_usage(bytes: &[u8]) -> Result<Usage, ProbeUnavailable> {
    #[derive(Deserialize)]
    struct Group {
        buckets: Vec<serde_json::Value>,
    }
    #[derive(Deserialize)]
    struct UsageData {
        groups: Vec<Group>,
    }
    #[derive(Deserialize)]
    struct UsageCommand {
        name: String,
        data: UsageData,
    }
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Report {
        Envelope {
            status: String,
            command: UsageCommand,
        },
        Named {
            groups: Vec<Group>,
        },
        Groups(Vec<Group>),
    }
    let groups = match serde_json::from_slice(bytes).map_err(|_| ProbeUnavailable)? {
        Report::Envelope { status, command } => {
            if status != "SUCCESS" || command.name != "usage" {
                return Err(ProbeUnavailable);
            }
            command.data.groups
        }
        Report::Named { groups } | Report::Groups(groups) => groups,
    };
    let mut usage = Usage {
        gemini: None,
        third_party: None,
    };
    for raw in groups.into_iter().flat_map(|g| g.buckets) {
        let bucket: UsageBucket = serde_json::from_value(raw).map_err(|_| ProbeUnavailable)?;
        let family = if bucket.id.starts_with("gemini-") {
            &mut usage.gemini
        } else if bucket.id.starts_with("3p-") {
            &mut usage.third_party
        } else {
            continue;
        };
        if bucket.window.is_empty() || !(0.0..=1.0).contains(&bucket.remaining_fraction) {
            return Err(ProbeUnavailable);
        }
        family.get_or_insert_with(Vec::new).push(bucket);
    }
    Ok(usage)
}

#[derive(Clone)]
pub struct NativeAntigravityCli {
    pub executable: PathBuf,
}
fn probe_environment(home: &Path) -> Result<Vec<(String, String)>, ProbeUnavailable> {
    if !home.is_absolute() {
        return Err(ProbeUnavailable);
    }
    let mut env = vec![
        (
            "HOME".into(),
            home.to_str().ok_or(ProbeUnavailable)?.to_owned(),
        ),
        ("AGY_CLI_FORCE_FILE_TOKEN_STORAGE".into(), "1".into()),
    ];
    for key in ["PATH", "LANG", "LC_ALL", "TERM", "TMPDIR"] {
        if let Ok(value) = std::env::var(key) {
            env.push((key.into(), value));
        }
    }
    Ok(env)
}

fn acp_environment(host_home: &Path) -> Result<Vec<(String, String)>, ProbeUnavailable> {
    let mut environment = probe_environment(host_home)?;
    for key in [
        "LC_CTYPE",
        "USER",
        "LOGNAME",
        "SHELL",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "XDG_CACHE_HOME",
        "XDG_STATE_HOME",
        "CARGO_HOME",
        "RUSTUP_HOME",
        "DEVELOPER_DIR",
        "SSH_AUTH_SOCK",
    ] {
        if let Ok(value) = std::env::var(key) {
            environment.push((key.into(), value));
        }
    }
    Ok(environment)
}

fn normalized_absolute(path: &Path) -> Result<PathBuf, ProbeUnavailable> {
    if !path.is_absolute() || path.to_str().is_none() {
        return Err(ProbeUnavailable);
    }
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            _ => normalized.push(component),
        }
    }
    Ok(normalized)
}

// AGY resolves --app-data-dir from the host's Gemini directory, even for
// profiles outside HOME. Neither directory has to exist to build the launch.
fn relative_path_between(from_dir: &Path, to_dir: &Path) -> Result<String, ProbeUnavailable> {
    let from = normalized_absolute(from_dir)?;
    let to = normalized_absolute(to_dir)?;
    let common = from
        .components()
        .zip(to.components())
        .take_while(|(a, b)| a == b)
        .count();
    let mut relative = PathBuf::new();
    for _ in from.components().skip(common) {
        relative.push("..");
    }
    relative.extend(to.components().skip(common));
    if relative.as_os_str().is_empty() || relative.is_absolute() {
        return Err(ProbeUnavailable);
    }
    relative
        .into_os_string()
        .into_string()
        .map_err(|_| ProbeUnavailable)
}

fn profile_app_data_dir(profile_home: &Path) -> PathBuf {
    profile_home.join(".gemini").join("antigravity-cli")
}

fn is_real_profile_directory(directory: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(directory) {
        Ok(metadata) if metadata.is_dir() => Ok(true),
        Ok(_) => {
            tracing::warn!("skipping Antigravity MCP cache cleanup at a non-directory path");
            Ok(false)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

pub(crate) fn managed_profile_home(
    router_root: &Path,
    profile_home: &Path,
) -> io::Result<Option<PathBuf>> {
    let router_root: PathBuf = router_root.components().collect();
    if !is_real_profile_directory(&router_root)? {
        return Ok(None);
    }
    let canonical_root = router_root.canonicalize()?;
    let Ok(account_home) = profile_home
        .strip_prefix(&canonical_root)
        .or_else(|_| profile_home.strip_prefix(&router_root))
        .and_then(|relative| relative.strip_prefix("antigravity-accounts"))
    else {
        return Ok(None);
    };
    let mut components = account_home.components();
    let (Some(Component::Normal(account)), Some(Component::Normal(home)), None) =
        (components.next(), components.next(), components.next())
    else {
        return Ok(None);
    };
    if home != "home" {
        return Ok(None);
    }

    let accounts = canonical_root.join("antigravity-accounts");
    let account = accounts.join(account);
    let profile = account.join(home);
    if std::env::var_os("HOME")
        .and_then(|home| PathBuf::from(home).canonicalize().ok())
        .is_some_and(|home| profile == home)
    {
        return Ok(None);
    }
    for directory in [&accounts, &account, &profile] {
        if !is_real_profile_directory(directory)? {
            return Ok(None);
        }
    }
    Ok(Some(profile))
}

fn is_router_mcp_cache_name(name: &OsStr) -> bool {
    let Some((server_name, hash)) = name.to_str().and_then(|name| name.rsplit_once('_')) else {
        return false;
    };
    matches!(
        server_name,
        "router-session" | "router-coordination" | "router-workspace"
    ) && hash.len() == 8
        && hash
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// Discard MCP caches for the previous Host listener before starting a managed AGY profile.
pub fn prune_stale_router_mcp_cache_dirs(
    router_root: &Path,
    profile_home: &Path,
) -> io::Result<usize> {
    let Some(profile_home) = managed_profile_home(router_root, profile_home)? else {
        return Ok(0);
    };
    let gemini_dir = profile_home.join(".gemini");
    let app_data_dir = profile_app_data_dir(&profile_home);
    let mcp_dir = app_data_dir.join("mcp");
    for directory in [&gemini_dir, &app_data_dir, &mcp_dir] {
        if !is_real_profile_directory(directory)? {
            return Ok(0);
        }
    }

    let mut pruned = 0;
    for entry in fs::read_dir(mcp_dir)? {
        let result = entry.and_then(|entry| {
            if !is_router_mcp_cache_name(&entry.file_name()) {
                return Ok(false);
            }
            let path = entry.path();
            if !fs::symlink_metadata(&path)?.is_dir() {
                return Ok(false);
            }
            fs::remove_dir_all(path)?;
            Ok(true)
        });
        match result {
            Ok(true) => pruned += 1,
            Ok(false) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                tracing::warn!(error = %error.kind(), "could not prune Antigravity MCP cache entry");
            }
        }
    }
    Ok(pruned)
}

/// Removes what earlier runs left in a managed AGY profile, before it starts. A failure is logged
/// and never holds up the start.
pub fn prune_earlier_runs(router_root: &Path, profile_home: &Path) {
    match prune_stale_router_mcp_cache_dirs(router_root, profile_home) {
        Ok(pruned) => tracing::debug!(pruned, "pruned stale Antigravity MCP caches"),
        Err(error) => {
            tracing::warn!(error = %error.kind(), "could not prune Antigravity MCP caches");
        }
    }
    match prune_session_process_logs(router_root, profile_home) {
        Ok(pruned) => tracing::debug!(pruned, "pruned Antigravity session logs"),
        Err(error) => {
            tracing::warn!(error = %error.kind(), "could not prune Antigravity session logs");
        }
    }
}

/// `agy acp --process-per-session` writes one log for each session beside the profile's own:
/// `acp.log.<process>`. Removes those of earlier runs before a managed AGY profile starts.
pub fn prune_session_process_logs(router_root: &Path, profile_home: &Path) -> io::Result<usize> {
    let Some(profile_home) = managed_profile_home(router_root, profile_home)? else {
        return Ok(0);
    };
    let mut pruned = 0;
    for entry in fs::read_dir(profile_home)? {
        let entry = entry?;
        if !is_session_process_log_name(&entry.file_name()) || !entry.file_type()?.is_file() {
            continue;
        }
        match fs::remove_file(entry.path()) {
            Ok(()) => pruned += 1,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(pruned)
}

fn is_session_process_log_name(name: &std::ffi::OsStr) -> bool {
    name.to_str()
        .and_then(|name| name.strip_prefix("acp.log."))
        .is_some_and(|process| {
            !process.is_empty() && process.bytes().all(|byte| byte.is_ascii_digit())
        })
}

fn ensure_profile_directories(profile_home: &Path, app_data_dir: &Path) -> io::Result<()> {
    let mut builder = DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    // System paths above the profile may be symlinks, including /var on macOS.
    let gemini_dir = profile_home.join(".gemini");
    for directory in [profile_home, &gemini_dir, app_data_dir] {
        let metadata = match fs::symlink_metadata(directory) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                builder.recursive(directory == profile_home);
                if let Err(error) = builder.create(directory)
                    && error.kind() != io::ErrorKind::AlreadyExists
                {
                    return Err(error);
                }
                fs::symlink_metadata(directory)?
            }
            Err(error) => return Err(error),
        };
        if !metadata.is_dir() {
            return Err(io::ErrorKind::NotADirectory.into());
        }
    }
    Ok(())
}

fn replace_settings(settings_path: &Path, settings: &Value) -> io::Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut slot = 0_u64;
    let (temporary, mut file) = loop {
        let name = format!(".settings.{}.{slot}.tmp", std::process::id());
        let path = settings_path.with_file_name(name);
        match options.open(&path) {
            Ok(file) => break (path, file),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => slot += 1,
            Err(error) => return Err(error),
        }
    };
    let result = (|| {
        serde_json::to_writer_pretty(&mut file, settings)?;
        file.write_all(b"\n")?;
        file.sync_all()?;
        fs::rename(&temporary, settings_path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

/// Grant AGY outbound access in this profile without replacing other user rules.
pub fn ensure_profile_acp_settings(profile_home: &Path) -> Result<(), ProbeUnavailable> {
    if !profile_home.is_absolute() {
        return Err(ProbeUnavailable);
    }
    let directory = profile_app_data_dir(profile_home);
    ensure_profile_directories(profile_home, &directory).map_err(|_| ProbeUnavailable)?;
    let settings_path = directory.join("settings.json");
    let mut settings: Value = match fs::symlink_metadata(&settings_path) {
        Ok(metadata) if metadata.is_file() => {
            let bytes = fs::read(&settings_path).map_err(|_| ProbeUnavailable)?;
            serde_json::from_slice(&bytes).map_err(|_| ProbeUnavailable)?
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => json!({}),
        _ => return Err(ProbeUnavailable),
    };
    let allow = settings
        .as_object_mut()
        .ok_or(ProbeUnavailable)?
        .entry("permissions")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or(ProbeUnavailable)?
        .entry("allow")
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .ok_or(ProbeUnavailable)?;
    let outbound = Value::String("read_url(*)".into());
    if allow.contains(&outbound) {
        return Ok(());
    }
    allow.push(outbound);
    replace_settings(&settings_path, &settings).map_err(|_| ProbeUnavailable)
}

#[cfg(unix)]
pub fn prepare_profile_for_launch(
    root: &Path,
    home: &Path,
    shared: Option<&Path>,
    allow_linking: bool,
) -> Result<(), ProbeUnavailable> {
    use crate::antigravity_topology_a::{
        TopologyAError, ensure_profile_topology_a_symlinks, verify_profile_topology_a_safety,
    };
    ensure_profile_acp_settings(home)?;
    if let Some(shared) = shared
        && !allow_linking
    {
        verify_profile_topology_a_safety(home, shared).map_err(|_| ProbeUnavailable)?;
    } else if let Some(shared) = shared {
        match ensure_profile_topology_a_symlinks(home, shared) {
            Ok(report) => tracing::debug!(?report, "prepared shared Antigravity profile"),
            Err(TopologyAError::UnmigratedExistingData { entries }) => tracing::warn!(
                count = entries.len(),
                "preserving unmigrated Antigravity profile without Topology A symlinks; run codex-router account antigravity merge-shared to migrate"
            ),
            Err(TopologyAError::SameAsSharedTarget) => tracing::warn!(
                "skipping Topology A symlinks because profile matches shared Antigravity directory"
            ),
            Err(_) => return Err(ProbeUnavailable),
        }
    }
    prune_earlier_runs(root, home);
    Ok(())
}
impl NativeAntigravityCli {
    pub fn launch(&self, profile_home: &Path) -> Result<ExternalProviderLaunch, ProbeUnavailable> {
        let host_home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .ok_or(ProbeUnavailable)?;
        self.launch_with_host_home(profile_home, &host_home)
    }

    fn launch_with_host_home(
        &self,
        profile_home: &Path,
        host_home: &Path,
    ) -> Result<ExternalProviderLaunch, ProbeUnavailable> {
        if !profile_home.is_absolute() || !host_home.is_absolute() {
            return Err(ProbeUnavailable);
        }
        let host_gemini_dir = host_home.join(".gemini");
        let app_data_dir =
            relative_path_between(&host_gemini_dir, &profile_app_data_dir(profile_home))?;
        let log = profile_home.join("acp.log");
        Ok(ExternalProviderLaunch {
            executable: self.executable.clone(),
            env_policy: LaunchEnvPolicy::ClearAndAllowlist,
            arguments: vec![
                "acp".into(),
                // `agy` keeps its workspace list and rules per process, not per session. Sharing one
                // process puts every session's folders into every prompt and discards the prompt cache.
                "--process-per-session".into(),
                "--gemini-dir".into(),
                host_gemini_dir.to_str().ok_or(ProbeUnavailable)?.into(),
                "--app-data-dir".into(),
                app_data_dir,
                "--disable-telemetry".into(),
                "--log-file".into(),
                log.to_str().ok_or(ProbeUnavailable)?.into(),
            ],
            environment: acp_environment(host_home)?,
            persistence_target: ProviderPersistenceTarget::Unspecified,
        })
    }
    pub fn login(&self, home: &Path) -> Result<Command, ProbeUnavailable> {
        self.command(home, &["login"])
    }
    fn command(&self, home: &Path, arguments: &[&str]) -> Result<Command, ProbeUnavailable> {
        let mut command = Command::new(&self.executable);
        command
            .env_clear()
            .envs(probe_environment(home)?)
            .args(arguments);
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        Ok(command)
    }
    async fn probe(
        &self,
        home: &Path,
        arguments: [&str; 2],
    ) -> Result<std::process::Output, ProbeUnavailable> {
        tokio::process::Command::from(self.command(home, &arguments)?)
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output()
            .await
            .map_err(|_| ProbeUnavailable)
    }
}
impl AntigravityCliPort for NativeAntigravityCli {
    fn status<'a>(&'a self, home: &'a Path) -> Probe<'a, Option<String>> {
        Box::pin(async move {
            let output = self.probe(home, ["login", "--status"]).await?;
            if output.status.code() == Some(1) {
                return Ok(None);
            }
            if !output.status.success() {
                return Err(ProbeUnavailable);
            }
            let bytes = if output.stdout.is_empty() {
                &output.stderr
            } else {
                &output.stdout
            };
            parse_status(std::str::from_utf8(bytes).map_err(|_| ProbeUnavailable)?)
        })
    }
    fn usage<'a>(&'a self, home: &'a Path) -> Probe<'a, Usage> {
        Box::pin(async move {
            let output = self.probe(home, ["usage", "--json"]).await?;
            if !output.status.success() {
                return Err(ProbeUnavailable);
            }
            parse_usage(&output.stdout)
        })
    }
}
#[cfg(test)]
#[path = "antigravity_profile_adapter_test.rs"]
mod tests;
