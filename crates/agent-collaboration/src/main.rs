fn main() {
    #[cfg(all(target_os = "macos", debug_assertions))]
    if let Err(error) = switchboard_local_peer_auth::OwnProgram::Collaboration
        .require_signed_debug_self(
            std::env::var_os("GITHUB_ACTIONS").is_some_and(|value| value == "true"),
        )
    {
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
            .is_some_and(|arg| arg == "--version" || arg == "-V")
    {
        println!("agent-collaboration {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    if arguments.len() == 1
        && arguments
            .first()
            .is_some_and(|arg| arg == "--help" || arg == "-h")
    {
        print!("{}", agent_collaboration::command_help());
        return;
    }
    let router_root = agent_collaboration::named_router_root(&arguments);
    let exit = run_command(arguments);
    // After the command's own work, and without a say in how it ended.
    agent_collaboration::announce_rex_pane(router_root);
    std::process::exit(exit);
}

fn run_command(arguments: Vec<std::ffi::OsString>) -> i32 {
    if agent_collaboration::is_message_command(&arguments) {
        return agent_collaboration::run_message_command(arguments);
    }
    if agent_collaboration::is_link_command(&arguments) {
        return agent_collaboration::run_link_command(arguments);
    }
    if agent_collaboration::is_schedule_command(&arguments) {
        return agent_collaboration::run_schedule_command(arguments);
    }
    if agent_collaboration::is_wake_command(&arguments) {
        return agent_collaboration::run_wake_command(arguments);
    }
    if agent_collaboration::is_keep_warm_command(&arguments) {
        return agent_collaboration::run_keep_warm_command(arguments);
    }
    if agent_collaboration::is_approval_command(&arguments) {
        return agent_collaboration::run_approval_command(arguments);
    }
    if agent_collaboration::is_skill_command(&arguments) {
        return agent_collaboration::run_skill_command(arguments);
    }
    if let Some(exit) = agent_collaboration::refuse_retired_command_group(&arguments) {
        return exit;
    }
    if arguments.first().is_some_and(|arg| arg == "conversation") {
        return agent_collaboration::run_conversation_command(arguments);
    }
    if arguments.first().is_some_and(|arg| arg == "sessions") {
        return agent_collaboration::run_session_inventory_command(arguments);
    }
    if arguments.first().is_some_and(|arg| arg == "events") {
        return agent_collaboration::run_event_command(arguments);
    }
    if arguments.first().is_some_and(|arg| arg == "native") {
        return agent_collaboration::run_native_command(arguments);
    }
    if arguments.first().is_some_and(|arg| arg == "acp") {
        return agent_collaboration::run_acp_command(arguments);
    }
    if arguments.first().is_some_and(|arg| arg == "whoami") {
        return agent_collaboration::run_whoami_command(arguments);
    }
    if arguments.first().is_some_and(|arg| arg == "endpoints") {
        return agent_collaboration::run_endpoint_command(arguments);
    }
    if arguments
        .first()
        .is_some_and(|arg| arg == "session" || arg == "turn")
    {
        return agent_collaboration::run_native_session_command(arguments);
    }
    if let Err(error) = agent_collaboration::run_arguments(arguments) {
        eprintln!("{error}");
        return error.exit_code();
    }
    0
}
