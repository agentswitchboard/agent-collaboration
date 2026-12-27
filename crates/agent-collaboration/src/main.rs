fn main() {
    // First, before any runtime, thread or client: this process's TLS provider.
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
    if agent_collaboration::is_message_command(&arguments) {
        std::process::exit(agent_collaboration::run_message_command(arguments));
    }
    if agent_collaboration::is_link_command(&arguments) {
        std::process::exit(agent_collaboration::run_link_command(arguments));
    }
    if agent_collaboration::is_schedule_command(&arguments) {
        std::process::exit(agent_collaboration::run_schedule_command(arguments));
    }
    if agent_collaboration::is_wake_command(&arguments) {
        std::process::exit(agent_collaboration::run_wake_command(arguments));
    }
    if agent_collaboration::is_keep_warm_command(&arguments) {
        std::process::exit(agent_collaboration::run_keep_warm_command(arguments));
    }
    if agent_collaboration::is_approval_command(&arguments) {
        std::process::exit(agent_collaboration::run_approval_command(arguments));
    }
    if agent_collaboration::is_skill_command(&arguments) {
        std::process::exit(agent_collaboration::run_skill_command(arguments));
    }
    if let Some(exit) = agent_collaboration::refuse_retired_command_group(&arguments) {
        std::process::exit(exit);
    }
    if arguments.first().is_some_and(|arg| arg == "conversation") {
        std::process::exit(agent_collaboration::run_conversation_command(arguments));
    }
    if arguments.first().is_some_and(|arg| arg == "sessions") {
        std::process::exit(agent_collaboration::run_session_inventory_command(
            arguments,
        ));
    }
    if arguments.first().is_some_and(|arg| arg == "events") {
        std::process::exit(agent_collaboration::run_event_command(arguments));
    }
    if arguments.first().is_some_and(|arg| arg == "native") {
        std::process::exit(agent_collaboration::run_native_command(arguments));
    }
    if arguments.first().is_some_and(|arg| arg == "acp") {
        std::process::exit(agent_collaboration::run_acp_command(arguments));
    }
    if arguments.first().is_some_and(|arg| arg == "whoami") {
        std::process::exit(agent_collaboration::run_whoami_command(arguments));
    }
    if arguments.first().is_some_and(|arg| arg == "endpoints") {
        std::process::exit(agent_collaboration::run_endpoint_command(arguments));
    }
    if arguments
        .first()
        .is_some_and(|arg| arg == "session" || arg == "turn")
    {
        std::process::exit(agent_collaboration::run_native_session_command(arguments));
    }
    if let Err(error) = agent_collaboration::run_arguments(arguments) {
        eprintln!("{error}");
        std::process::exit(error.exit_code());
    }
}
