//! Isolated Route A launcher. Only the Claude proxy uses an existing debug root.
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

async fn launch_provider(
    options: &LaunchOptions,
) -> HostResult<(Vec<ExternalProviderStartup>, Option<Child>)> {
    let mut providers = Vec::new();
    let mut child = None;
    if let Some(command) = &options.claude {
        let mut binding = ExternalProviderLaunchBinding::claude(
            command.executable.clone(),
            command.arguments.clone(),
        )?;
        if let Some(proxy) = &options.proxy {
            child = Some(launch_proxy(options, proxy, &mut binding)?);
        }
        providers.push(ExternalProviderStartup::Launch(binding));
    }
    if let Some(command) = &options.antigravity {
        let mut binding = ExternalProviderLaunchBinding::antigravity(
            command.executable.clone(),
            command.arguments.clone(),
        )?;
        let root = options.run.join("antigravity-root");
        match options.mode {
            LaunchMode::Fresh => {
                let account = uuid::uuid!("019f0000-0000-7000-8000-00000000a901");
                binding
                    .register_fixture_profile(&root, account)
                    .await
                    .map_err(|error| std::io::Error::other(error.to_string()))?;
            }
            LaunchMode::Resume => {
                binding.antigravity_root = Some(root);
                binding.fixture_principal = Some("fixture".into());
            }
        }
        providers.push(ExternalProviderStartup::Launch(binding));
    }
    if let Some(command) = &options.cursor {
        providers.push(ExternalProviderStartup::Launch(
            ExternalProviderLaunchBinding::cursor(
                command.executable.clone(),
                command.arguments.clone(),
            )?,
        ));
    }
    Ok((providers, child))
}
fn launch_proxy(
    options: &LaunchOptions,
    proxy: &launch_options::ClaudeProxy,
    binding: &mut ExternalProviderLaunchBinding,
) -> HostResult<Child> {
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
    Ok(child)
}
/// Codex can publish a symlink to a socket in its own private directory.
/// Only the rendezvous name inside the locked run directory belongs to this Host.
async fn clear_stale_codex_socket(
    socket: &std::path::Path,
    clock: &dyn RuntimeClock,
) -> HostResult<()> {
    use std::io::ErrorKind;
    use std::os::unix::fs::{FileTypeExt, MetadataExt};

    let entry = match socket.symlink_metadata() {
        Ok(meta) => meta,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    let owner = rustix::process::geteuid().as_raw();
    if entry.uid() != owner {
        return Err("expected an owned Codex socket".into());
    }
    match socket.metadata() {
        // The daemon can remove its socket while leaving our rendezvous link behind.
        Err(error) if entry.is_symlink() && error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
        Ok(endpoint) if endpoint.uid() == owner && endpoint.file_type().is_socket() => {
            match router_clock::timeout(
                clock,
                Duration::from_millis(250),
                tokio::net::UnixStream::connect(socket),
            )
            .await?
            {
                Err(error) if error.kind() == ErrorKind::ConnectionRefused => {}
                Err(error) => return Err(error.into()),
                Ok(_) => return Err("Codex socket is still live".into()),
            }
        }
        Ok(_) => return Err("expected an owned Codex socket".into()),
    }
    let current = socket.symlink_metadata()?;
    if (current.dev(), current.ino()) != (entry.dev(), entry.ino()) {
        return Err("Codex socket changed during the probe".into());
    }
    std::fs::remove_file(socket)?;
    Ok(())
}

async fn start_codex(
    options: &LaunchOptions,
    clock: &dyn RuntimeClock,
    child: &mut Option<Child>,
) -> HostResult<Option<Arc<codex_native_integration::NativeSchemaExport>>> {
    let Some(executable) = &options.codex_executable else {
        return Ok(None);
    };
    let socket = options.run.join("codex-native.sock");
    if options.mode == LaunchMode::Resume {
        clear_stale_codex_socket(&socket, clock).await?;
    }
    let identity = codex_native_integration::executable_identity(executable).await?;
    let output = options
        .run
        .join("codex-schema")
        .join(String::from(collaboration_runtime::new_service_uuid()?));
    let export = codex_native_integration::NativeSchemaExport::generate(&identity, &output).await?;
    let process = child.insert(
        Command::new(identity.canonical_path())
            .args(["app-server", "--listen"])
            .arg(format!("unix://{}", socket.display()))
            .env("CODEX_HOME", options.run.join("codex-home"))
            .stdout(std::process::Stdio::null())
            .kill_on_drop(true)
            .spawn()?,
    );
    let ready = async {
        loop {
            if process.try_wait()?.is_some() {
                return Err(std::io::Error::other("Codex exited during startup"));
            }
            match tokio::net::UnixStream::connect(&socket).await {
                Ok(_) => return Ok(()),
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
                    ) =>
                {
                    clock.sleep_for(Duration::from_millis(50)).await
                }
                Err(e) => return Err(e),
            }
        }
    };
    router_clock::timeout(clock, Duration::from_secs(15), ready).await??;
    Ok(Some(Arc::new(export)))
}

fn backend_observation_time(
    clock: &dyn RuntimeClock,
) -> HostResult<collaboration_protocol::ObservationTimestamp> {
    Ok(clock
        .utc_now()
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
        .try_into()?)
}

async fn start_runtime(
    options: &LaunchOptions,
    central: &LocalCentral,
    clock: Arc<dyn RuntimeClock>,
    providers: Vec<ExternalProviderStartup>,
    export: Option<Arc<codex_native_integration::NativeSchemaExport>>,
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
        codex_home: options.run.join(if export.is_some() {
            "codex-home"
        } else {
            "empty-codex-catalog"
        }),
        peer_registry_directory: Some(options.run.join("peer-registry")),
        backend_socket: options.run.join(if export.is_some() {
            "codex-native.sock"
        } else {
            "unused-native.sock"
        }),
        mcp_bind: std::net::SocketAddr::from(([127, 0, 0, 1], 0)),
        mcp_stdio_bridge: None,
        owner_human_id: None,
        native_schema: export.clone(),
        remote_control_server_name: None,
    };
    let mut runtime = Box::pin(
        CollaborationRuntime::runtime_test_start_with_authenticated_message_system(
            inputs,
            providers,
            start,
            clock.clone(),
        ),
    )
    .await?;
    let admission = async {
        if let Some(export) = export {
            runtime
                .backend_ready(
                    backend_observation_time(clock.as_ref())?,
                    Some(codex_router_host::BackendSchemaEvidence {
                        running_executable: export.executable(),
                        export: &export,
                    }),
                )
                .await?;
        }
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
    instance
        .clear_stale_endpoint_sockets(&options.run.join("agent-communication"))
        .await?;
    // Keep the existing proxy database exclusive without creating or rewriting shared files.
    let _proxy_lock = options
        .proxy
        .as_ref()
        .map(|proxy| -> HostResult<_> {
            let lock = host_context::private_file(&proxy.root.join("host.lock"))?;
            lock.try_lock()?;
            Ok(lock)
        })
        .transpose()?;
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    let central = LocalCentral::start(&options.run, clock.clone()).await?;
    let mut proxy = None;
    let mut codex = None;
    let result: HostResult<()> = async {
        let export = start_codex(&options, clock.as_ref(), &mut codex).await?;
        let (binding, child) = launch_provider(&options).await?;
        proxy = child;
        let (mut runtime, context) = Box::pin(start_runtime(
            &options, &central, clock, binding, export, previous,
        ))
        .await?;
        let stopped: HostResult<()> = async {
            context.publish()?;
            tokio::select! {
                result = tokio::signal::ctrl_c() => result?,
                _signal = terminate.recv() => {},
                _failure = runtime.listener_failure() => {},
                status = async {
                    match &mut codex {
                        Some(child) => child.wait().await,
                        None => std::future::pending().await,
                    }
                } => return Err(format!("Codex exited: {:?}", status?).into()),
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
    let codex_reaped = reap_child(codex).await;
    let reaped = reap_child(proxy).await;
    central.close().await?;
    codex_reaped?;
    reaped?;
    result
}
async fn reap_child(child: Option<Child>) -> std::io::Result<()> {
    if let Some(mut child) = child {
        if child.try_wait()?.is_none() {
            child.kill().await
        } else {
            Ok(())
        }
    } else {
        Ok(())
    }
}
