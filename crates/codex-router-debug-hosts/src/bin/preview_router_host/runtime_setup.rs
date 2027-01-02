//! What a preview Mac's folder holds before its Host starts, and how that Host is composed.

use super::{
    PreviewResult,
    launch_options::PreviewLaunch,
    loopback_enrollment::{EnrolledMac, LinkReadiness, message_system},
};
use codex_native_integration::{
    AppServerCommandSpec, CodexPaths, CodexRouterProfile, DebugCodexProfile,
};
use codex_router_host::{
    AppServerLaunchPlan, ChildCommandSpec, ChildOutput, ExternalProviderLaunchBinding,
    ExternalProviderStartup, HostConfig, HostConfigInputs, HostCoordinationPaths, HostDeadlines,
    HostSessionKeyCustodyFixture, ManagedChildLaunchPlans, McpStdioBridge,
    ProviderConfigurationEntry, read_provider_settings, router_collaboration_directory,
};
use codex_router_secret_store::{
    data_key_custody::{KeychainAccess, KeychainAccessError, KeychainDataKeyCustody},
    file_backend::FileSecretStore,
    local_router_token::LocalRouterTokenService,
};
use collaboration_protocol::ProviderKind;
use std::{
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io::{self, Read as _, Write as _},
    net::{Ipv4Addr, SocketAddr},
    os::unix::fs::{DirBuilderExt as _, FileTypeExt as _, MetadataExt as _, OpenOptionsExt as _},
    path::Path,
    sync::Arc,
};
use tokio::sync::watch;
use zeroize::Zeroizing;

const PREVIEW_LOCK: &str = "preview.lock";
const HOST_LOCK: &str = "host.lock";
const SESSION_CUSTODY: &str = "preview-session-custody";
const RUN_KEY_FILE: &str = "run.key";
/// One run's databases, each with its `-wal` and `-shm` files.
const RUN_DATABASES: [&str; 4] = [
    "credentials.sqlite",
    "machine_local.sqlite",
    "provider-operations.sqlite",
    "session-log.sqlite",
];
const RUN_FILES: [&str; 2] = [HOST_LOCK, "host.sock"];
/// `mcp-tokens` holds the bearers of chats that `credentials.sqlite` admitted, so both go together.
const RUN_FOLDERS: [&str; 3] = ["agent-communication", "mcp-tokens", SESSION_CUSTODY];
const DATABASE_SUFFIXES: [&str; 4] = ["", "-wal", "-shm", "-journal"];

/// Held for the life of the process; a second preview Host on this root stops here.
pub(super) struct PreparedRoot {
    _exclusive: File,
    pub custody: KeychainDataKeyCustody,
}

fn lock_preview(router_root: &Path) -> PreviewResult<File> {
    let exclusive = lock_file(&router_root.join(PREVIEW_LOCK))
        .map_err(|error| format!("another preview Host uses this root: {error}"))?;
    refuse_running_host(router_root)?;
    Ok(exclusive)
}

pub(super) fn prepare_root_resume(router_root: &Path) -> PreviewResult<PreparedRoot> {
    let exclusive = lock_preview(router_root)?;
    if !router_root
        .join(switchboard_credentials_store::CREDENTIALS_DATABASE)
        .symlink_metadata()?
        .is_file()
    {
        return Err("resume requires a regular credentials database".into());
    }
    let folder = router_root.join(SESSION_CUSTODY);
    let metadata = folder.symlink_metadata()?;
    let uid = nix::unistd::geteuid().as_raw();
    if !metadata.is_dir() || metadata.uid() != uid || metadata.mode() & 0o7777 != 0o700 {
        return Err("resume requires a private custody directory".into());
    }
    let key = RunKeychain::load(&folder.join(RUN_KEY_FILE), uid)?;
    Ok(PreparedRoot {
        _exclusive: exclusive,
        custody: KeychainDataKeyCustody::with_keychain(folder, Arc::new(key)),
    })
}

/// Clears what the last run enrolled or registered, and keeps the signed-in accounts.
pub(super) fn prepare_root(router_root: &Path) -> PreviewResult<PreparedRoot> {
    let exclusive = lock_preview(router_root)?;
    // Before the proxy starts: a root it finds undeclared would send it to the login Keychain.
    drop(FileSecretStore::initialize_debug_plaintext(
        &router_root.join("secrets"),
    )?);
    validate_reset_targets(router_root)?;
    reset_last_run(router_root)?;
    let custody_folder = router_root.join(SESSION_CUSTODY);
    fs::DirBuilder::new().mode(0o700).create(&custody_folder)?;
    let key = RunKeychain::generate()?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(rustix::fs::OFlags::NOFOLLOW.bits().cast_signed())
        .open(custody_folder.join(RUN_KEY_FILE))?;
    file.write_all(&key.0[..])?;
    file.sync_all()?;
    Ok(PreparedRoot {
        _exclusive: exclusive,
        custody: KeychainDataKeyCustody::with_keychain(custody_folder, Arc::new(key)),
    })
}

fn lock_file(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .custom_flags(rustix::fs::OFlags::NOFOLLOW.bits().cast_signed())
        .open(path)?;
    file.try_lock().map_err(io::Error::from)?;
    Ok(file)
}

fn refuse_running_host(router_root: &Path) -> PreviewResult<()> {
    match File::open(router_root.join(HOST_LOCK)) {
        Ok(lock) => lock
            .try_lock()
            .map_err(|_| "a Host still runs on this root".into()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn validate_reset_target(path: &Path, expected: fn(&fs::Metadata) -> bool) -> io::Result<()> {
    match path.symlink_metadata() {
        Ok(metadata) if expected(&metadata) => Ok(()),
        Ok(_) => Err(io::Error::other(format!(
            "unexpected reset target: {}",
            path.display()
        ))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn validate_reset_targets(router_root: &Path) -> io::Result<()> {
    for database in RUN_DATABASES {
        for suffix in DATABASE_SUFFIXES {
            validate_reset_target(
                &router_root.join(format!("{database}{suffix}")),
                fs::Metadata::is_file,
            )?;
        }
    }
    validate_reset_target(&router_root.join(HOST_LOCK), fs::Metadata::is_file)?;
    validate_reset_target(&router_root.join("host.sock"), |metadata| {
        metadata.is_file() || metadata.file_type().is_socket()
    })?;
    for folder in RUN_FOLDERS {
        validate_reset_target(&router_root.join(folder), fs::Metadata::is_dir)?;
    }
    Ok(())
}

fn visit_run_files(router_root: &Path, visit: impl Fn(&Path) -> io::Result<()>) -> io::Result<()> {
    for database in RUN_DATABASES {
        for suffix in DATABASE_SUFFIXES {
            visit(&router_root.join(format!("{database}{suffix}")))?;
        }
    }
    for file in RUN_FILES {
        visit(&router_root.join(file))?;
    }
    Ok(())
}

fn reset_last_run(router_root: &Path) -> io::Result<()> {
    visit_run_files(router_root, remove_run_file)?;
    for folder in RUN_FOLDERS {
        let folder = router_root.join(folder);
        match folder.symlink_metadata() {
            // A link would lead the removal out of this root.
            Ok(metadata) if !metadata.is_dir() => {
                return Err(io::Error::other(format!(
                    "{} is not a folder",
                    folder.display()
                )));
            }
            Ok(_) => fs::remove_dir_all(folder)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

fn remove_run_file(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// Shared by restarts of the same preview. A fresh start removes it with the sealed databases.
struct RunKeychain(Zeroizing<[u8; 32]>);

impl RunKeychain {
    fn load(path: &Path, uid: u32) -> PreviewResult<Self> {
        let mut file = OpenOptions::new()
            .read(true)
            .custom_flags(
                (rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK)
                    .bits()
                    .cast_signed(),
            )
            .open(path)?;
        let metadata = file.metadata()?;
        if !metadata.is_file()
            || metadata.uid() != uid
            || metadata.mode() & 0o7777 != 0o600
            || metadata.len() != 32
        {
            return Err("expected a private 32-byte preview run key".into());
        }
        let mut key = Zeroizing::new([0; 32]);
        file.read_exact(key.as_mut())?;
        Ok(Self(key))
    }

    fn generate() -> PreviewResult<Self> {
        let mut key = Zeroizing::new([0; 32]);
        getrandom::fill(key.as_mut()).map_err(|_| "no randomness for the run's key")?;
        Ok(Self(key))
    }
}

impl KeychainAccess for RunKeychain {
    fn read_secret(&self, _: &str, _: &str) -> Result<Option<Vec<u8>>, KeychainAccessError> {
        Ok(Some(self.0.to_vec()))
    }

    fn add_secret(&self, _: &str, _: &str, _: &[u8]) -> Result<(), KeychainAccessError> {
        Err(KeychainAccessError::Unavailable)
    }
}

fn read_codex_token(path: &Path) -> PreviewResult<Zeroizing<String>> {
    const MAX_BYTES: u16 = 4096;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(
            (rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK)
                .bits()
                .cast_signed(),
        )
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err("--codex-token-file must name a regular file".into());
    }
    let mut token = Zeroizing::new(String::new());
    let size = file
        .take(u64::from(MAX_BYTES) + 1)
        .read_to_string(&mut token)?;
    if size > usize::from(MAX_BYTES) || token.trim().is_empty() {
        return Err("--codex-token-file must contain a token in at most 4096 bytes".into());
    }
    Ok(token)
}

/// Creates a private login for the selected proxy without replacing an existing login.
pub(super) fn write_codex_login(launch: &PreviewLaunch) -> PreviewResult<()> {
    let login = if let Some(proxy) = &launch.codex_proxy {
        let token = read_codex_token(&proxy.token_file)?;
        serde_json::json!({ "OPENAI_API_KEY": token.trim() })
    } else {
        let secrets = launch.router_root.join("secrets");
        let token = LocalRouterTokenService::new(FileSecretStore::open(&secrets)?)
            .ensure_local_token(&secrets)?;
        serde_json::json!({ "OPENAI_API_KEY": token.token().expose_secret() })
    };
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(launch.codex_home.join("auth.json"))
        .map_err(|error| format!("the preview Codex folder must have no login yet: {error}"))?;
    file.write_all(&serde_json::to_vec(&login)?)?;
    file.sync_all()?;
    Ok(())
}

/// The whole Host as `codex-router host` builds it, with the preview's two debug-only seams.
pub(super) async fn compose_host(
    launch: &PreviewLaunch,
    mac: &EnrolledMac,
    custody: KeychainDataKeyCustody,
    started: watch::Sender<Option<LinkReadiness>>,
) -> PreviewResult<(HostConfig, ManagedChildLaunchPlans)> {
    let codex_paths = CodexPaths::from_codex_home(launch.codex_home.clone());
    let collaboration = router_collaboration_directory(&launch.router_root);
    let bridge = McpStdioBridge {
        executable: launch.router_binary.clone(),
        arguments: vec!["mcp-stdio-bridge".to_owned()],
    };
    let mut config = HostConfig::new(HostConfigInputs {
        coordination_paths: HostCoordinationPaths::for_router_root(&launch.router_root),
        router_endpoint: SocketAddr::from((Ipv4Addr::LOCALHOST, launch.port)),
        mcp_bind: launch.mcp_bind,
        app_server_socket: launch.app_server_socket.clone(),
        managed_executable: codex_paths.managed_executable(),
        deadlines: HostDeadlines::production(),
    })
    .with_debug_port_isolation(true)
    .with_collaboration_directory(collaboration.clone(), launch.codex_home.clone())
    .with_agent_skills(switchboard_agent_skill::AgentSkills::new(
        launch.home.clone(),
        launch.router_root.clone(),
    ))
    .with_personal_settings(switchboard_harness_setup::PersonalSettings::in_home(
        launch.home.clone(),
    ))
    .with_message_system_fixture(message_system(mac, started))
    .with_session_key_custody_fixture(HostSessionKeyCustodyFixture::new(custody));
    #[cfg(all(target_os = "macos", debug_assertions))]
    {
        let self_pin = switchboard_local_peer_auth::PinnedTestProgram::current_process(
            switchboard_local_peer_auth::OwnProgram::Router,
        )
        .map_err(|error| {
            format!("could not pin preview router process for local socket auth: {error:?}")
        })?;
        config = config.with_own_program_policy(
            switchboard_local_peer_auth::OwnProgramPolicy::debug_build_with_pinned_test(vec![
                self_pin,
            ]),
        );
    }
    for startup in provider_startups(launch, &bridge)? {
        config = config.with_external_provider_startup(startup);
    }
    codex_native_integration::prepare_router_tool_locations(&launch.home).await;
    let app_server = app_server_plan(launch, &codex_paths)
        .await?
        .with_schema_directory(collaboration);
    let children = ManagedChildLaunchPlans::new(Some(proxy_command(launch)), app_server);
    Ok((config.with_mcp_stdio_bridge(bridge), children))
}

async fn app_server_plan(
    launch: &PreviewLaunch,
    codex_paths: &CodexPaths,
) -> PreviewResult<AppServerLaunchPlan> {
    let codex_port = launch
        .codex_proxy
        .as_ref()
        .map_or(launch.port, |proxy| proxy.port);
    let profile = DebugCodexProfile::read_for_isolated_launch(&launch.codex_home, codex_port)?;
    let spec = AppServerCommandSpec::new(
        codex_paths,
        &CodexRouterProfile::new(codex_port),
        &launch.app_server_socket,
    )
    .with_debug_profile(&profile);
    let executable = codex_paths.managed_executable();
    let identity = codex_native_integration::executable_identity(&executable).await?;
    let version = codex_native_integration::managed_executable_version(&executable).await?;
    let mut command = ChildCommandSpec::new(spec.executable())
        .with_arguments(spec.arguments())
        .with_output(ChildOutput::Telemetry);
    for (key, value) in spec.environment() {
        command = command.with_environment(key, value);
    }
    Ok(AppServerLaunchPlan::new(command, identity, version))
}

fn proxy_command(launch: &PreviewLaunch) -> ChildCommandSpec {
    ChildCommandSpec::new(launch.router_binary.clone())
        .with_arguments([
            OsString::from("serve"),
            OsString::from("--port"),
            OsString::from(launch.port.to_string()),
            OsString::from("--state-db"),
            codex_router_state::provider_proxy_database_path(&launch.router_root).into_os_string(),
            OsString::from("--secret-root"),
            launch.router_root.join("secrets").into_os_string(),
            OsString::from("--require-debug-isolation"),
        ])
        .with_output(ChildOutput::Telemetry)
}

fn provider_startups(
    launch: &PreviewLaunch,
    bridge: &McpStdioBridge,
) -> PreviewResult<Vec<ExternalProviderStartup>> {
    let settings = read_provider_settings(&launch.router_root)?;
    if settings.harness_accounts_v2() {
        return Err(
            "harnessAccountsV2 keeps its key in the login Keychain; a preview may not".into(),
        );
    }
    let work_roots = settings.work_roots(&launch.home, &std::env::temp_dir());
    let entries = [
        (ProviderKind::ClaudeCode, Some(settings.claude())),
        (ProviderKind::Cursor, Some(settings.cursor())),
        (ProviderKind::Antigravity, settings.antigravity()),
    ];
    entries
        .into_iter()
        .filter_map(|(provider, entry)| Some((provider, entry?)))
        .map(|(provider, entry)| {
            Ok(
                provider_startup(provider, entry, &launch.router_root, bridge)?
                    .with_work_roots(&work_roots),
            )
        })
        .collect()
}

fn provider_startup(
    provider: ProviderKind,
    entry: &ProviderConfigurationEntry,
    router_root: &Path,
    bridge: &McpStdioBridge,
) -> PreviewResult<ExternalProviderStartup> {
    if !entry.enabled {
        return Ok(ExternalProviderStartup::unavailable(
            provider,
            "switched off in this preview's settings.jsonc".to_owned(),
            "sign in once in a lasting preview root and pass it to preview up".to_owned(),
        )?);
    }
    // The preview can wrap Node to select its isolated upstream. That launch
    // always names the SDK module and carries no adapter arguments.
    if provider == ProviderKind::ClaudeCode
        && (!entry.arguments.is_empty() || (entry.executable.is_some() && entry.sdk_path.is_none()))
    {
        return Ok(ExternalProviderStartup::unavailable(
            provider,
            "Claude ACP launch settings have been retired".to_owned(),
            "remove the legacy executable and arguments or regenerate the preview settings with sdkPath".to_owned(),
        )?);
    }
    let executable = entry
        .executable
        .clone()
        .unwrap_or_else(|| ExternalProviderLaunchBinding::default_executable(provider).into());
    let mut binding =
        ExternalProviderLaunchBinding::built_in(provider, executable, entry.arguments.clone())?
            .with_mcp_stdio_bridge(bridge.clone());
    if provider == ProviderKind::ClaudeCode
        && let Some(path) = &entry.sdk_path
    {
        binding.launch.environment.push((
            "SWITCHBOARD_CLAUDE_SDK_PATH".to_owned(),
            path.to_str().ok_or("invalid SDK path")?.to_owned(),
        ));
    }
    if let Some(setting) = entry.cache_warm {
        binding = binding.with_cache_warm(setting);
    }
    if provider == ProviderKind::Antigravity {
        binding.antigravity_root = Some(router_root.to_path_buf());
        binding.antigravity_shared_app_data_dir = std::env::var_os("HOME")
            .map(std::path::PathBuf::from)
            .filter(|p| p.is_absolute())
            .map(|p| p.join(".gemini/antigravity-cli"));
    }
    Ok(ExternalProviderStartup::Launch(Box::new(binding)))
}

#[cfg(test)]
#[path = "runtime_setup_test.rs"]
mod tests;
