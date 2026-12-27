//! Command-line entry points for codex-router.

use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use codex_native_integration::DEFAULT_ROUTER_PORT;
use codex_router_auth::live_quota::DEFAULT_CHATGPT_BACKEND_BASE_URL;
use codex_router_core::local_auth::LocalRouterTokenRecord;
use codex_router_proxy::server::{
    LoopbackBindAddress, LoopbackRouterRuntime, LoopbackRouterRuntimeConfig,
};
use codex_router_proxy::session_account_affinity_cache::DEFAULT_SESSION_PIN_IDLE_TTL;
#[cfg(debug_assertions)]
use codex_router_proxy::upstream::ClaudeUpstreamEndpoint;
use codex_router_proxy::upstream::UpstreamEndpoint;
use codex_router_secret_store::{
    file_backend::FileSecretStore, runtime_credential_store::RuntimeCredentialStore,
};

pub mod account;
#[cfg(unix)]
mod central_command;
mod credential_runtime;
mod credential_upkeep_worker;
pub mod doctor;
mod doctor_command;
#[cfg(unix)]
#[doc(hidden)]
pub mod enrollment_command;
#[cfg(unix)]
mod enrollment_process;
#[cfg(unix)]
mod enrollment_status;
mod harness_account_command;
pub use harness_account_command::HarnessAccountCommandError;
mod host_command;
mod live;
mod mcp_stdio_bridge_command;
mod presentation;
pub mod profile;
pub mod quota;
mod quota_reset;
mod secret_store_factory;
mod session_approval_wait;
mod session_command;
mod session_command_contract;
mod session_full_access_command;
#[cfg(test)]
mod session_test_host;
mod setup_command;
mod telemetry;
pub mod token;

use account::AccountCommand;
use host_command::HostCommand;
use live::LiveCommand;
use profile::{CodexRouterProfile, CodexRouterProfileWriter};
use quota::{QuotaCommand, QuotaCommandError};
use token::{LocalRouterTokenService, Shell, TokenCommandError, export_token_assignment};

mod profile_preview;
mod token_reload_watcher;
mod websocket_reporting;
use profile_preview::write_profile_preview;
use token_reload_watcher::LocalTokenReloadWatcher;
#[cfg(test)]
use websocket_reporting::websocket_registry_report_value;
use websocket_reporting::{
    validate_websocket_registry_report_file, write_websocket_registry_report_file,
};

mod cli_command_errors;
pub use cli_command_errors::CliError;
mod cli_context;
pub use cli_context::CliContext;
#[cfg(test)]
use cli_context::validate_debug_app_server_socket;
pub(crate) use cli_context::{DEFAULT_ROUTER_ROOT_DIR, HELP_TEXT, app_server_socket_or_default};

pub(crate) fn router_root_or_default(router_root: Option<PathBuf>) -> Result<PathBuf, CliError> {
    router_root.map_or_else(default_router_root, Ok)
}

pub(crate) fn router_secret_root_or_default(
    router_root: Option<PathBuf>,
) -> Result<PathBuf, CliError> {
    router_root.map_or_else(|| Ok(default_router_root()?.join("secrets")), Ok)
}

pub(crate) fn default_router_root() -> Result<PathBuf, CliError> {
    cli_context::default_router_root_option().ok_or(CliError::HomeDirectoryUnavailable)
}

#[cfg(test)]
fn default_router_root_from_environment(
    home: Option<OsString>,
    debug_router_root: Option<OsString>,
    use_home_default: Option<OsString>,
    use_debug_defaults: bool,
) -> Result<PathBuf, CliError> {
    cli_context::default_router_root_from_environment_option(
        home,
        debug_router_root,
        use_home_default,
        use_debug_defaults,
    )
    .ok_or(CliError::HomeDirectoryUnavailable)
}
mod cli_argument_parsing;
pub(crate) use cli_argument_parsing::ArgumentParser;
use cli_argument_parsing::{CliCommand, ProfileCommand, TokenCommand};

const DEFAULT_MAX_SNAPSHOT_AGE_SECONDS: u64 = 300;
const DEFAULT_SESSION_PIN_IDLE_TTL_SECONDS: u64 = DEFAULT_SESSION_PIN_IDLE_TTL.as_secs();
const LOCAL_TOKEN_ENV_VAR: &str = "CODEX_ROUTER_TOKEN";

/// Installs this process's post-quantum TLS provider before anything else runs.
///
/// Every entry below calls this first, before telemetry, threads or clients. On
/// refusal it reports the conflict and returns the startup failure exit code.
fn install_tls_provider_or_refuse_start() -> Result<(), i32> {
    switchboard_outbound_tls::install_post_quantum_tls_provider().map_err(|conflict| {
        let _ = writeln!(std::io::stderr(), "{}", CliError::from(conflict));
        2
    })
}

/// Installs the TLS provider for a unit test that reaches a client without
/// passing through one of the entries above, as those entries would first.
#[cfg(test)]
pub(crate) fn install_tls_provider_for_test() {
    switchboard_outbound_tls::install_post_quantum_tls_provider().expect("TLS provider");
}

/// Runs the process CLI.
pub fn run() -> i32 {
    if let Err(exit_code) = install_tls_provider_or_refuse_start() {
        return exit_code;
    }
    let _telemetry_guard = telemetry::init_from_env(telemetry::TelemetryMode::EnvironmentOnly);
    let run_span = telemetry::run_span();
    let _run_span_guard = run_span.enter();
    let context = CliContext::from_process();
    let args = std::env::args_os();
    let mut stdout = std::io::stdout();
    let mut stderr = std::io::stderr();
    if let Err(error) = run_with_io(args, &context, &mut stdout, &mut stderr) {
        let _ = writeln!(stderr, "{error}");
        return 2;
    }
    0
}

/// Runs the process CLI with native async command support.
pub async fn run_async() -> i32 {
    if let Err(exit_code) = install_tls_provider_or_refuse_start() {
        return exit_code;
    }
    let args = std::env::args_os().collect::<Vec<_>>();
    let context = CliContext::from_process();
    let parsed_command = CliCommand::parse(args.clone());
    // Its stdout carries only JSON-RPC, so it starts before any telemetry.
    if let Ok(CliCommand::McpStdioBridge {
        url,
        re2_schema_patterns,
        bearer_token_file,
    }) = &parsed_command
    {
        return mcp_stdio_bridge_command::run_mcp_stdio_bridge_process(
            url,
            *re2_schema_patterns,
            bearer_token_file.as_deref(),
        )
        .await;
    }
    let uses_async_dispatch = matches!(&parsed_command, Ok(CliCommand::Quota(_)))
        || matches!(&parsed_command, Ok(CliCommand::HarnessAccount(_)))
        || matches!(&parsed_command, Ok(CliCommand::Host(_)))
        || matches!(&parsed_command, Ok(CliCommand::Doctor(_)))
        || matches!(&parsed_command, Ok(CliCommand::Setup(_)))
        || matches!(&parsed_command, Ok(CliCommand::Session(_)));
    #[cfg(unix)]
    let uses_async_dispatch = uses_async_dispatch
        || matches!(
            &parsed_command,
            Ok(CliCommand::Central(_) | CliCommand::Enroll(_) | CliCommand::EnrollmentStatus(_))
        );
    if !uses_async_dispatch {
        return std::thread::spawn(move || run_sync_process_args(args))
            .join()
            .unwrap_or(2);
    }
    let telemetry_mode = match &parsed_command {
        Ok(CliCommand::Host(command)) if command.runs_foreground() => {
            telemetry::TelemetryMode::ForegroundHost
        }
        _ => telemetry::TelemetryMode::EnvironmentOnly,
    };
    let telemetry_guard = telemetry::init_from_env(telemetry_mode);
    let telemetry_shutdown = telemetry_guard.shutdown_handle();
    let run_span = telemetry::run_span();
    let _run_span_guard = run_span.enter();
    let mut stdout = std::io::stdout();
    let mut stderr = std::io::stderr();
    if let Err(error) = Box::pin(run_with_io_async_with_telemetry(
        args,
        &context,
        &mut stdout,
        &mut stderr,
        Some(telemetry_shutdown),
    ))
    .await
    {
        #[cfg(unix)]
        if let CliError::Central(central) = &error
            && let Some(code) = central.outcome_exit_code()
        {
            return code;
        }
        let _ = writeln!(stderr, "{error}");
        return 2;
    }
    0
}

/// Runs the compiled quota-reset PTY harness entry without environment telemetry.
///
/// The installed `codex-router` binary does not reference this feature-gated entry point.
#[cfg(feature = "quota-reset-test-harness")]
#[doc(hidden)]
pub async fn run_quota_reset_test_harness() -> i32 {
    if let Err(exit_code) = install_tls_provider_or_refuse_start() {
        return exit_code;
    }
    let args = std::env::args_os();
    let context = CliContext::new(Vec::new());
    let mut stdout = std::io::stdout();
    let mut stderr = std::io::stderr();
    if let Err(error) =
        quota_reset::run_quota_reset_test_harness_with_io(args, &context, &mut stdout, &mut stderr)
            .await
    {
        let _ = writeln!(stderr, "{error}");
        return 2;
    }
    0
}

fn run_sync_process_args(args: Vec<OsString>) -> i32 {
    let _telemetry_guard = telemetry::init_from_env(telemetry::TelemetryMode::EnvironmentOnly);
    let run_span = telemetry::run_span();
    let _run_span_guard = run_span.enter();
    let context = CliContext::from_process();
    let mut stdout = std::io::stdout();
    let mut stderr = std::io::stderr();
    if let Err(error) = run_with_io(args, &context, &mut stdout, &mut stderr) {
        let _ = writeln!(stderr, "{error}");
        return 2;
    }
    0
}

/// Executes CLI args while allowing selected commands to remain natively async.
pub async fn run_with_io_async<W, E>(
    args: Vec<OsString>,
    context: &CliContext,
    stdout: &mut W,
    stderr: &mut E,
) -> Result<(), CliError>
where
    W: std::io::Write + Send,
    E: std::io::Write,
{
    switchboard_outbound_tls::install_post_quantum_tls_provider()?;
    Box::pin(run_with_io_async_with_telemetry(
        args, context, stdout, stderr, None,
    ))
    .await
}

async fn run_with_io_async_with_telemetry<W, E>(
    args: Vec<OsString>,
    context: &CliContext,
    stdout: &mut W,
    stderr: &mut E,
    telemetry_shutdown: Option<telemetry::TelemetryShutdownHandle>,
) -> Result<(), CliError>
where
    W: std::io::Write + Send,
    E: std::io::Write,
{
    match CliCommand::parse(args.clone())? {
        CliCommand::HarnessAccount(command) => {
            Box::pin(harness_account_command::run_harness_account_command(
                command,
                context,
                stdout,
                std::sync::Arc::new(router_clock::SystemRuntimeClock::new()),
            ))
            .await
            .map_err(CliError::HarnessAccount)
        }
        CliCommand::Quota(command) => {
            quota::run_quota_command(
                stdout,
                command,
                context.stdin_is_terminal(),
                context.stdout_is_terminal(),
                context.stdout_terminal_width(),
            )
            .await?;
            stderr.flush().map_err(CliError::Stderr)
        }
        #[cfg(unix)]
        CliCommand::Central(command) => {
            central_command::run_central_command(
                command,
                context.stdin_is_terminal() && context.stdout_is_terminal(),
                stdout,
                stderr,
            )
            .await?;
            stderr.flush().map_err(CliError::Stderr)
        }
        #[cfg(unix)]
        CliCommand::Enroll(arguments) => {
            let router_root = router_root_or_default(arguments.router_root.clone())?;
            enrollment_process::enroll_from_process(arguments, &router_root, stdout).await?;
            stderr.flush().map_err(CliError::Stderr)
        }
        #[cfg(unix)]
        CliCommand::EnrollmentStatus(arguments) => {
            let router_root = router_root_or_default(arguments.router_root)?;
            enrollment_process::enrollment_status_from_process(&router_root, stdout).await?;
            stderr.flush().map_err(CliError::Stderr)
        }
        CliCommand::Host(command) => {
            Box::pin(host_command::run_host_command(
                stdout,
                command,
                context,
                telemetry_shutdown,
            ))
            .await?;
            stderr.flush().map_err(CliError::Stderr)
        }
        CliCommand::Doctor(command) => {
            let router_root = router_root_or_default(command.router_root)?;
            doctor_command::run_doctor_command(&router_root, command.json, context, stdout).await?;
            stderr.flush().map_err(CliError::Stderr)
        }
        CliCommand::Setup(command) => {
            let router_root = router_root_or_default(command.router_root.clone())?;
            let clock = std::sync::Arc::new(router_clock::SystemRuntimeClock::default());
            Box::pin(setup_command::run_setup_command(
                command,
                &router_root,
                context,
                clock,
                stdout,
            ))
            .await?;
            stderr.flush().map_err(CliError::Stderr)
        }
        CliCommand::Session(command) => {
            session_command::run_session_command(command, context, stdout).await?;
            stderr.flush().map_err(CliError::Stderr)
        }
        _ => run_with_io(args, context, stdout, stderr),
    }
}

fn run_serve_command_with_upkeep_start(
    stdout: &mut impl Write,
    command: cli_argument_parsing::ServeCommand,
    credential_store: RuntimeCredentialStore,
    upkeep_start: impl FnOnce(
        &Path,
        RuntimeCredentialStore,
    ) -> Result<
        credential_upkeep_worker::CredentialUpkeepWorker,
        credential_upkeep_worker::CredentialUpkeepStartError,
    >,
) -> Result<(), CliError> {
    run_serve_command_with_upkeep_start_and_token_reload_observer(
        stdout,
        command,
        credential_store,
        upkeep_start,
        |_generation| {},
    )
}

fn run_serve_command_with_upkeep_start_and_token_reload_observer(
    stdout: &mut impl Write,
    command: cli_argument_parsing::ServeCommand,
    credential_store: RuntimeCredentialStore,
    upkeep_start: impl FnOnce(
        &Path,
        RuntimeCredentialStore,
    ) -> Result<
        credential_upkeep_worker::CredentialUpkeepWorker,
        credential_upkeep_worker::CredentialUpkeepStartError,
    >,
    token_reload_observer: impl Fn(codex_router_core::ids::TokenGeneration) + Send + 'static,
) -> Result<(), CliError> {
    let mut runtime_config = base_serve_runtime_config(&command)?;
    let state_db = command.state_db.clone();
    let secret_root = command.secret_root.clone();
    if let Some(audit_file) = command.audit_file.clone() {
        runtime_config = runtime_config.with_audit_file(audit_file);
    }
    if let Some(report_file) = command.websocket_registry_report_file.clone() {
        validate_websocket_registry_report_file(&report_file)?;
        runtime_config = runtime_config.with_websocket_registry_report_file(report_file);
    }
    let local_token_store =
        FileSecretStore::open(&secret_root).map_err(TokenCommandError::SecretStore)?;
    let token_service = LocalRouterTokenService::new(local_token_store.clone());
    let local_token = token_service.ensure_local_token(&secret_root)?;
    let initial_token_generation = local_token.generation();
    let (mut runtime_config, quota_refresh_interval) =
        configure_serve_claude_edge_runtime(runtime_config, &command, local_token.clone());
    if command.require_local_token {
        runtime_config = runtime_config.with_required_local_token(local_token);
    }
    if let Some(now_unix_seconds) = command.now_unix_seconds {
        runtime_config =
            runtime_config.with_quota_clock(now_unix_seconds, command.max_snapshot_age_seconds);
    }
    let runtime = LoopbackRouterRuntime::start(runtime_config, credential_store.clone())?;
    let local_auth_reloader = runtime.local_auth_reloader();
    let _token_reload_watcher =
        LocalTokenReloadWatcher::start(local_token_store, initial_token_generation, move |auth| {
            let current_generation = auth.current_generation();
            local_auth_reloader.reload_auth(auth);
            token_reload_observer(current_generation);
        });

    crate::presentation::host::render_progress_event(
        stdout,
        codex_router_host::HostProgress::RouterReady,
    )
    .map_err(CliError::Stdout)?;
    writeln!(stdout, "listening: {}", runtime.local_addr()).map_err(CliError::Stdout)?;
    let _credential_upkeep_worker = upkeep_start(&state_db, credential_store.clone())?;
    let _quota_refresh_worker = if command.background_quota_refresh_enabled {
        Some(quota::start_background_quota_refresh_worker(
            state_db,
            secret_root,
            credential_store,
            DEFAULT_CHATGPT_BACKEND_BASE_URL.to_owned(),
            quota_refresh_interval,
            runtime.websocket_quota_floor_notifier(),
        )?)
    } else {
        None
    };
    let handled_connections = runtime.serve_protocol_connections(command.max_connections)?;
    if let Some(report_file) = command.websocket_registry_report_file {
        write_websocket_registry_report_file(&report_file, handled_connections, &runtime)?;
    }
    Ok(())
}

fn base_serve_runtime_config(
    command: &cli_argument_parsing::ServeCommand,
) -> Result<LoopbackRouterRuntimeConfig, CliError> {
    let router_root = command.state_db.parent().unwrap_or_else(|| Path::new("."));
    #[cfg(debug_assertions)]
    let isolated_debug = command.require_debug_isolation;
    #[cfg(not(debug_assertions))]
    let isolated_debug = false;
    let port = codex_router_host::resolve_router_port(router_root, isolated_debug, command.port)?;
    let bind_address = LoopbackBindAddress::new(&command.listen_host, port.port)?;
    let upstream_endpoint = UpstreamEndpoint::new(command.upstream_base_url.clone())?;
    let runtime_config = LoopbackRouterRuntimeConfig::new_tokenless(
        bind_address,
        upstream_endpoint,
        command.state_db.clone(),
        command.secret_root.clone(),
    )
    .with_session_pin_idle_ttl(Duration::from_secs(command.session_pin_idle_ttl_seconds))
    .with_claude_five_hour_reserve_percent(command.claude_five_hour_reserve_percent);
    #[cfg(debug_assertions)]
    let runtime_config = if let Some(base_url) = &command.debug_claude_upstream_base_url {
        let endpoint = ClaudeUpstreamEndpoint::isolated_debug_override(
            base_url.clone(),
            command.require_debug_isolation,
        )?;
        runtime_config.with_debug_claude_upstream_endpoint(endpoint)
    } else {
        runtime_config
    };
    Ok(runtime_config)
}

fn configure_serve_claude_edge_runtime(
    runtime_config: LoopbackRouterRuntimeConfig,
    command: &cli_argument_parsing::ServeCommand,
    local_token: LocalRouterTokenRecord,
) -> (LoopbackRouterRuntimeConfig, Duration) {
    let quota_refresh_interval = Duration::from_secs(command.quota_refresh_interval_seconds);
    (
        runtime_config.with_claude_edge_local_token(local_token, quota_refresh_interval),
        quota_refresh_interval,
    )
}

#[cfg(test)]
#[path = "session_pin_idle_ttl_tests.rs"]
mod session_pin_idle_ttl_tests;

/// Executes CLI args with process-independent IO.
pub fn run_with_io<I, W, E>(
    args: I,
    context: &CliContext,
    stdout: &mut W,
    stderr: &mut E,
) -> Result<(), CliError>
where
    I: IntoIterator<Item = OsString>,
    W: std::io::Write,
    E: std::io::Write,
{
    switchboard_outbound_tls::install_post_quantum_tls_provider()?;
    let command = CliCommand::parse(args)?;
    match command {
        CliCommand::Serve(command) => {
            #[cfg(debug_assertions)]
            if command.allow_plaintext_file_secrets {
                secret_store_factory::initialize_plaintext_debug_root(&command.secret_root)
                    .map_err(|_| CliError::CredentialStoreOpen)?;
            }
            let credential_store =
                secret_store_factory::open_cli_secret_store(&command.secret_root)
                    .map_err(|_| CliError::CredentialStoreOpen)?;
            run_serve_command_with_upkeep_start(
                stdout,
                command,
                credential_store,
                credential_upkeep_worker::start_background_credential_upkeep_worker,
            )?;
        }
        CliCommand::Token(TokenCommand::Init { router_root }) => {
            let store =
                FileSecretStore::open(&router_root).map_err(TokenCommandError::SecretStore)?;
            let service = LocalRouterTokenService::new(store);
            let record = service.ensure_local_token(&router_root)?;
            writeln!(stdout, "generation: {}", record.generation().as_u64())
                .map_err(CliError::Stdout)?;
        }
        CliCommand::Token(TokenCommand::Rotate { router_root }) => {
            let store =
                FileSecretStore::open(router_root).map_err(TokenCommandError::SecretStore)?;
            let service = LocalRouterTokenService::new(store);
            let record = service.rotate()?;
            writeln!(stdout, "generation: {}", record.generation().as_u64())
                .map_err(CliError::Stdout)?;
        }
        CliCommand::Token(TokenCommand::Export { router_root, shell }) => {
            let store =
                FileSecretStore::open(router_root).map_err(TokenCommandError::SecretStore)?;
            let service = LocalRouterTokenService::new(store);
            let record = service.load_current()?;
            let assignment =
                export_token_assignment(LOCAL_TOKEN_ENV_VAR, record.token().expose_secret(), shell);
            stdout
                .write_all(assignment.as_bytes())
                .map_err(CliError::Stdout)?;
        }
        CliCommand::Profile(ProfileCommand::Print { port }) => {
            let rendered = CodexRouterProfile::new(port).render();
            stdout
                .write_all(rendered.as_bytes())
                .map_err(CliError::Stdout)?;
        }
        CliCommand::Profile(ProfileCommand::Doctor) => {
            let _ = context.env_var(LOCAL_TOKEN_ENV_VAR);
            stdout
                .write_all(b"local router token: not required\n")
                .map_err(CliError::Stdout)?;
        }
        CliCommand::Profile(ProfileCommand::Write {
            port,
            codex_home,
            dry_run,
            approve_codex_home_write,
        }) => {
            let profile = CodexRouterProfile::new(port);
            let writer = CodexRouterProfileWriter::new(codex_home);
            if dry_run {
                let preview = writer.dry_run(&profile)?;
                writeln!(stdout, "target: {}", preview.target_path().display())
                    .map_err(CliError::Stdout)?;
                write_profile_preview(stdout, &preview).map_err(CliError::Stdout)?;
            } else {
                let written_path = writer.write(&profile, approve_codex_home_write)?;
                writeln!(stdout, "wrote: {}", written_path.display()).map_err(CliError::Stdout)?;
            }
        }
        CliCommand::Account(command) => account::run_account_command(stdout, command)?,
        CliCommand::Quota(_) => return Err(QuotaCommandError::AsyncDispatchRequired.into()),
        CliCommand::Live(command) => live::run_live_command(stdout, command)?,
        CliCommand::HarnessAccount(_) => {
            return Err(CliError::HarnessAccount(
                HarnessAccountCommandError::AsyncDispatchRequired,
            ));
        }
        CliCommand::Host(_) | CliCommand::Session(_) => {
            return Err(CliError::HostRequiresAsyncDispatch);
        }
        CliCommand::Doctor(_) | CliCommand::Setup(_) => {
            return Err(CliError::DoctorRequiresAsyncDispatch);
        }
        #[cfg(unix)]
        CliCommand::Central(central_command::CentralCommand::Help(text)) => {
            stdout
                .write_all(text.as_bytes())
                .map_err(CliError::Stdout)?;
        }
        #[cfg(unix)]
        CliCommand::Central(_) => {
            return Err(central_command::CentralCommandError::AsyncDispatchRequired.into());
        }
        #[cfg(unix)]
        CliCommand::Enroll(_) | CliCommand::EnrollmentStatus(_) => {
            return Err(CliError::EnrollmentRequiresAsyncDispatch);
        }
        CliCommand::McpStdioBridge { .. } => return Err(CliError::McpStdioBridgeRequiresProcessIo),
        CliCommand::Version => {
            writeln!(stdout, "codex-router {}", env!("CARGO_PKG_VERSION"))
                .map_err(CliError::Stdout)?;
        }
        CliCommand::SetupHelp(text) => {
            stdout
                .write_all(text.as_bytes())
                .map_err(CliError::Stdout)?;
        }
        CliCommand::Help(text) => {
            stdout
                .write_all(text.as_bytes())
                .map_err(CliError::Stdout)?;
        }
    }

    stderr.flush().map_err(CliError::Stderr)?;
    Ok(())
}

/// Returns this crate's package name.
#[must_use]
pub const fn package_name() -> &'static str {
    "codex-router-cli"
}

#[cfg(test)]
#[path = "cli_contract_tests.rs"]
mod tests;

#[cfg(test)]
mod serve_port_configuration_tests;
