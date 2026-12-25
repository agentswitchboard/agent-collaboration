//! Isolated Route A launcher. Only the Claude proxy uses an existing debug root.
#[path = "authenticated_provider_debug_host/antigravity_enrollment.rs"]
mod antigravity_enrollment;
#[path = "authenticated_provider_debug_host/fixture_keychain.rs"]
mod fixture_keychain;
#[path = "authenticated_provider_debug_host/host_context.rs"]
mod host_context;
#[path = "authenticated_provider_debug_host/launch_options.rs"]
mod launch_options;
#[path = "authenticated_provider_debug_host/local_central_stack.rs"]
mod local_central_stack;
use clap::Parser;
use codex_router_host::{
    CollaborationRuntime, CollaborationRuntimeInputs, ExternalProviderLaunchBinding,
    ExternalProviderStartup, HostCoordinationPaths, HostInstance, MessageSystemTestStart,
};
use codex_router_secret_store::{SecretStore, file_backend::FileSecretStore, model::SecretKey};
use launch_options::{Arguments, LaunchMode, LaunchOptions};
use local_central_stack::LocalCentral;
use router_clock::RuntimeClock;
use std::{path::PathBuf, sync::Arc, time::Duration};
use tokio::process::{Child, Command};
type HostResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

fn main() -> HostResult<()> {
    switchboard_outbound_tls::install_post_quantum_tls_provider()?;
    let home = PathBuf::from(std::env::var_os("HOME").ok_or("missing home")?);
    let options = Arguments::parse().validate(
        &home,
        std::env::var_os("CLAUDE_CODE_EXECUTABLE").map(PathBuf::from),
    )?;
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(Box::pin(serve(options)))
}
fn launch_provider(
    options: &LaunchOptions,
) -> HostResult<(ExternalProviderLaunchBinding, Option<Child>)> {
    let command = &options.provider;
    let Some(proxy) = options.proxy() else {
        if options.antigravity_home().is_some() {
            let mut binding =
                ExternalProviderLaunchBinding::antigravity(command.executable.clone(), Vec::new())?;
            binding.antigravity_root = Some(options.router_root());
            return Ok((binding, None));
        }
        return Ok((
            ExternalProviderLaunchBinding::cursor(
                command.executable.clone(),
                command.arguments.clone(),
            )?,
            None,
        ));
    };
    let mut binding = ExternalProviderLaunchBinding::claude(
        command.executable.clone(),
        command.arguments.clone(),
    )?;
    let secrets = proxy.root.join("secrets");
    let token = FileSecretStore::open_read_only(secrets.clone())?
        .read_secret(&SecretKey::new("local_router_token")?)?;
    if token.expose_secret().is_empty() {
        return Err("missing proxy token".into());
    }
    binding.launch.environment = vec![
        (
            "CLAUDE_CODE_EXECUTABLE".into(),
            proxy.claude.to_str().ok_or("invalid Claude path")?.into(),
        ),
        (
            "ANTHROPIC_BASE_URL".into(),
            format!("http://127.0.0.1:{}/anthropic", proxy.port),
        ),
        (
            "ANTHROPIC_AUTH_TOKEN".into(),
            token.expose_secret().to_owned(),
        ),
    ];
    drop(std::net::TcpListener::bind(("127.0.0.1", proxy.port))?);
    let child = Command::new(&proxy.binary)
        .args([
            "serve",
            "--require-debug-isolation",
            "--port",
            &proxy.port.to_string(),
            "--state-db",
        ])
        .arg(proxy.root.join("provider-proxy.sqlite"))
        .arg("--secret-root")
        .arg(secrets)
        .arg("--audit-file")
        .arg(options.run.join("router-audit.jsonl"))
        .stdout(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    Ok((binding, Some(child)))
}
async fn start_runtime(
    options: &LaunchOptions,
    central: &LocalCentral,
    clock: Arc<dyn RuntimeClock>,
    provider: ExternalProviderLaunchBinding,
    previous: Option<host_context::Enrollment>,
) -> HostResult<(CollaborationRuntime, host_context::HostContext)> {
    let custody = fixture_keychain::session_custody(&options.run, options.mode)?;
    let (record, message_system) = central.enroll(options, clock.clone(), previous).await?;
    let start = MessageSystemTestStart {
        router_root: options.router_root(),
        message_system,
        local_owner_proofs: switchboard_ticket_authority::LocalOwnerProofAuthority::new(
            rustix::process::geteuid().as_raw(),
        )?
        .verifier(),
        tailscale: None,
        session_key_custody: Some(custody),
    };
    let inputs = CollaborationRuntimeInputs {
        directory: options.run.join("agent-communication"),
        codex_home: options.run.join("empty-codex-catalog"),
        peer_registry_directory: Some(options.run.join("peer-registry")),
        backend_socket: options.run.join("unused-native.sock"),
        mcp_bind: std::net::SocketAddr::from(([127, 0, 0, 1], 0)),
        mcp_stdio_bridge: None,
        owner_human_id: None,
        native_schema: None,
        remote_control_server_name: None,
    };
    let mut runtime = Box::pin(
        CollaborationRuntime::runtime_test_start_with_authenticated_message_system(
            inputs,
            vec![ExternalProviderStartup::Launch(provider)],
            start,
            clock.clone(),
        ),
    )
    .await?;
    let admission = async {
        runtime.configure_provider_operation_retention(None).await?;
        central.admit_parent(options, &runtime, &record).await
    };
    let result =
        router_clock::timeout(clock.as_ref(), Duration::from_secs(30), Box::pin(admission))
            .await
            .map_err(Into::into)
            .and_then(std::convert::identity);
    if let Err(error) = result {
        runtime.shutdown().await?;
        return Err(error);
    }
    Ok((
        runtime,
        host_context::HostContext::from_enrollment(options, &record),
    ))
}
async fn serve(options: LaunchOptions) -> HostResult<()> {
    let clock: Arc<dyn RuntimeClock> = Arc::new(router_clock::SystemRuntimeClock::new());
    host_context::prepare_directory(&options)?;
    let instance = HostInstance::acquire(HostCoordinationPaths::new(
        options.run.join("operator.sock"),
        options.run.join("host.lock"),
    ))?;
    let previous = match options.mode {
        LaunchMode::Resume => Some(host_context::read_enrollment(&options)?),
        LaunchMode::Fresh => None,
    };
    antigravity_enrollment::prepare_profile(&options, clock.as_ref()).await?;
    instance
        .clear_stale_endpoint_sockets(&options.run.join("agent-communication"))
        .await?;
    // Keep the existing proxy database exclusive without creating or rewriting shared files.
    let _proxy_lock = options
        .proxy()
        .map(|proxy| -> HostResult<_> {
            let lock = host_context::private_file(&proxy.root.join("host.lock"))?;
            lock.try_lock()?;
            Ok(lock)
        })
        .transpose()?;
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    let central = LocalCentral::start(&options.run, clock.clone()).await?;
    let mut proxy = None;
    let result: HostResult<()> = async {
        let (binding, child) = launch_provider(&options)?;
        proxy = child;
        let (mut runtime, context) =
            Box::pin(start_runtime(&options, &central, clock, binding, previous)).await?;
        let stopped: HostResult<()> = async {
            context.publish()?;
            tokio::select! {
                result = tokio::signal::ctrl_c() => result?,
                _signal = terminate.recv() => {},
                _failure = runtime.listener_failure() => {},
                status = async {
                    match &mut proxy {
                        Some(child) => child.wait().await,
                        None => std::future::pending().await,
                    }
                } => return Err(format!("proxy exited: {:?}", status?).into()),
            }
            Ok(())
        }
        .await;
        runtime.shutdown().await?;
        stopped
    }
    .await;
    let reaped = if let Some(mut child) = proxy {
        if child.try_wait()?.is_none() {
            child.kill().await
        } else {
            Ok(())
        }
    } else {
        Ok(())
    };
    central.close().await?;
    reaped?;
    result
}
