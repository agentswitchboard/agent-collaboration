/// Installs the post-quantum TLS provider on the main thread, before the Tokio
/// runtime (and its worker threads) exists, then runs the CLI on that runtime.
fn main() {
    #[cfg(all(target_os = "macos", debug_assertions))]
    if let Err(error) = switchboard_local_peer_auth::OwnProgram::Router.require_signed_debug_self(
        std::env::var_os("GITHUB_ACTIONS").is_some_and(|value| value == "true"),
    ) {
        eprintln!("{error}");
        std::process::exit(2);
    }
    if let Err(conflict) = switchboard_outbound_tls::install_post_quantum_tls_provider() {
        eprintln!("{conflict}");
        std::process::exit(2);
    }
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(2);
        }
    };
    std::process::exit(runtime.block_on(codex_router_cli::run_async()));
}
