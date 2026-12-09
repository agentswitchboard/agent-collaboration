/// Installs the post-quantum TLS provider on the main thread, before the Tokio
/// runtime (and its worker threads) exists, then runs the CLI on that runtime.
fn main() {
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
