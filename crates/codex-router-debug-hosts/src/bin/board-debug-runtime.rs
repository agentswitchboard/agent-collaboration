//! Isolated collaboration listener for owned Host startup and shutdown tests.
use codex_router_host::{CollaborationRuntime, CollaborationRuntimeInputs};
use collaboration_protocol::ServiceManifest;
#[path = "board-debug-runtime/shutdown_signals.rs"]
mod shutdown_signals;
use std::{
    error::Error,
    io,
    net::{Ipv4Addr, SocketAddr},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

fn validate_debug_directory(directory: &Path, port: u16) -> io::Result<PathBuf> {
    let invalid = || {
        io::Error::other("select a private absolute temporary directory and a nonproduction port")
    };
    if !directory.is_absolute() || port == 8787 {
        return Err(invalid());
    }
    let directory = directory.canonicalize()?;
    let temporary_roots = [
        std::env::temp_dir().canonicalize()?,
        Path::new("/tmp").canonicalize()?,
    ];
    let metadata = directory.metadata()?;
    if !metadata.is_dir()
        || metadata.permissions().mode() & 0o077 != 0
        || !temporary_roots
            .iter()
            .any(|root| directory.starts_with(root) && &directory != root)
    {
        return Err(invalid());
    }
    Ok(directory)
}

/// Installs the post-quantum TLS provider before the Tokio runtime exists.
fn main() -> Result<(), Box<dyn Error>> {
    #[cfg(all(target_os = "macos", debug_assertions))]
    if let Err(error) = switchboard_local_peer_auth::require_signed_debug_process(
        switchboard_local_peer_auth::BOARD_DEBUG_RUNTIME_IDENTIFIER,
        "board-debug-runtime",
        std::env::var_os("GITHUB_ACTIONS").is_some_and(|value| value == "true"),
    ) {
        eprintln!("{error}");
        std::process::exit(2);
    }
    switchboard_outbound_tls::install_post_quantum_tls_provider()?;
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(Box::pin(run_board_runtime()))
}

async fn run_board_runtime() -> Result<(), Box<dyn Error>> {
    if !cfg!(debug_assertions) {
        return Err("board-debug-runtime requires a debug build".into());
    }
    let arguments: Vec<_> = std::env::args_os().skip(1).collect();
    let [directory, port] = arguments.as_slice() else {
        return Err("usage: board-debug-runtime <private temporary directory> <MCP port>".into());
    };
    let port: u16 = port.to_str().ok_or("port must be UTF-8")?.parse()?;
    let directory = validate_debug_directory(Path::new(directory), port)?;
    let home = PathBuf::from(std::env::var_os("HOME").ok_or("HOME unavailable")?);
    // Keep the normal Codex state path. No native process or stored-session read
    // is requested by this launcher; the native endpoint remains unavailable.
    let inputs = CollaborationRuntimeInputs {
        mcp_stdio_bridge: None,
        owner_human_id: None,
        directory: directory.clone(),
        codex_home: home.join(".codex"),
        backend_socket: directory.join("absent-native.sock"),
        mcp_bind: SocketAddr::from((Ipv4Addr::LOCALHOST, port)),
        native_schema: None,
        peer_registry_directory: Some(directory.join("absent-peer-registry")),
        remote_control_server_name: None,
    };
    let own_program_policy = {
        #[cfg(all(target_os = "macos", debug_assertions))]
        {
            let mut pins = Vec::new();
            if let Ok(self_pin) = switchboard_local_peer_auth::PinnedTestProgram::current_process(
                switchboard_local_peer_auth::OwnProgram::Router,
            ) {
                pins.push(self_pin);
            }
            switchboard_local_peer_auth::OwnProgramPolicy::debug_build_with_pinned_test(pins)
        }
        #[cfg(not(all(target_os = "macos", debug_assertions)))]
        {
            switchboard_local_peer_auth::OwnProgramPolicy::for_current_build()
        }
    };
    let mut runtime = CollaborationRuntime::start_with_external_providers_and_policy(
        inputs,
        Vec::new(),
        own_program_policy,
    )
    .await?;
    let manifest: ServiceManifest =
        serde_json::from_slice(&std::fs::read(directory.join("service.json"))?)?;
    let mut shutdown_signals = match shutdown_signals::ShutdownSignals::register_handlers() {
        Ok(signals) => signals,
        Err(error) => {
            return match runtime.shutdown().await {
                Ok(()) => Err(error.into()),
                Err(cleanup) => {
                    Err(format!("shutdown signal setup: {error}; cleanup: {cleanup}").into())
                }
            };
        }
    };
    #[cfg(all(debug_assertions, feature = "runtime-test-support"))]
    let hold_before_serve = directory.join("fixture-hold-before-serve").is_file();
    println!(
        "{}",
        serde_json::json!({"kind":"boardDebugRuntimeReady","directory":directory,
            "mcp":manifest.mcp,"nativeBackend":"absent"})
    );
    #[cfg(all(debug_assertions, feature = "runtime-test-support"))]
    if hold_before_serve {
        println!(
            "{}",
            serde_json::json!({"kind":"boardDebugRuntimeBeforeServeHeld","directory":directory})
        );
    }
    let outcome = wait_for_shutdown(&mut runtime, &mut shutdown_signals).await;
    let shutdown = runtime.shutdown().await;
    outcome?;
    shutdown?;
    Ok(())
}

async fn wait_for_shutdown(
    runtime: &mut CollaborationRuntime,
    shutdown_signals: &mut shutdown_signals::ShutdownSignals,
) -> io::Result<()> {
    tokio::select! {
        result = shutdown_signals.wait_for_signal() => result,
        error = runtime.listener_failure() => Err(io::Error::other(error)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[expect(
        clippy::panic_in_result_fn,
        reason = "Contract assertions fail the test while fixture errors propagate."
    )]
    fn launcher_refuses_nonprivate_or_nontemporary_state() -> Result<(), Box<dyn Error>> {
        assert!(validate_debug_directory(Path::new("/"), 0).is_err());
        assert!(validate_debug_directory(Path::new("."), 0).is_err());
        let directory = tempfile::tempdir()?;
        std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o755))?;
        assert!(validate_debug_directory(directory.path(), 0).is_err());
        std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700))?;
        assert_eq!(
            validate_debug_directory(directory.path(), 0)?,
            directory.path().canonicalize()?
        );
        Ok(())
    }

    #[test]
    #[expect(
        clippy::panic_in_result_fn,
        reason = "Contract assertions fail the test while fixture errors propagate."
    )]
    fn launcher_refuses_the_production_port() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700))?;
        assert!(validate_debug_directory(directory.path(), 8787).is_err());
        assert!(validate_debug_directory(directory.path(), 0).is_ok());
        Ok(())
    }
}
