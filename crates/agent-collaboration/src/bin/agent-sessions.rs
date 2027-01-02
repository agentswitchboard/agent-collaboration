//! Standalone terminal session picker.

fn main() {
    #[cfg(all(target_os = "macos", debug_assertions))]
    if let Err(error) = switchboard_local_peer_auth::OwnProgram::Sessions.require_signed_debug_self(
        std::env::var_os("GITHUB_ACTIONS").is_some_and(|value| value == "true"),
    ) {
        eprintln!("{error}");
        std::process::exit(2);
    }
    if let Err(conflict) = switchboard_outbound_tls::install_post_quantum_tls_provider() {
        eprintln!("{conflict}");
        std::process::exit(2);
    }
    let arguments: Vec<_> = std::env::args_os().skip(1).collect();
    if arguments.len() == 1
        && arguments
            .first()
            .is_some_and(|argument| argument == "--version" || argument == "-V")
    {
        println!("agent-sessions {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    if arguments.len() == 1
        && arguments
            .first()
            .is_some_and(|argument| argument == "--help" || argument == "-h")
    {
        print!("{}", agent_collaboration::session_command_help());
        return;
    }
    if let Err(error) = agent_collaboration::run_arguments(arguments) {
        eprintln!("{error}");
        std::process::exit(error.exit_code());
    }
}
