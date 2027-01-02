//! Command-line and terminal interfaces to the collaboration SDK.
mod session_environment;
pub use session_environment::CliContext;
use session_environment::app_server_socket_or_default;
pub use session_environment::{RunArgumentsFailure, run_arguments};
#[cfg(feature = "quota-reset-test-harness")]
mod claude_terminal_test_harness;
mod details_client_composition;
mod session_client_composition;
#[path = "session_command_dispatch.rs"]
mod sessions;
#[cfg(feature = "quota-reset-test-harness")]
pub fn run_sessions_picker_test_harness() -> std::io::Result<()> {
    if std::env::args().nth(2).as_deref() == Some("--claude-terminal-lifecycle") {
        claude_terminal_test_harness::run()
    } else if std::env::args().nth(2).as_deref() == Some("--provider-filter-storyboard") {
        agent_session_tui::session_picker::run_sessions_picker_test_harness()
    } else {
        sessions::run_stored_model_terminal_fixture()
    }
}

/// Public executable usage generated from its argument parser.
#[must_use]
pub fn command_help() -> String {
    let help = format!(
        "{}\nCollaboration:\n  conversation create --endpoint ID --cwd PATH --access write-restricted|workspace-write [--operation-id UUID] [--mode ID] [--model ID] [--effort LEVEL] [--fork SESSION] [--generation JSON] [--full-access-approval-id UUID] [--timeout-seconds 300] --json\n  conversation settings set --target ADDRESS --actor ADDRESS --setting mode|model|effort --value ID [--full-access-approval-id UUID] --json\n  conversation settings accept --target ADDRESS --actor ADDRESS --json\n  conversation prompt --endpoint ID --new|--session ID|--fork ID|--to ADDRESS [--cwd PATH] [--operation-id UUID] [--prompt-operation-id UUID] [--generation JSON] --text-file PATH --json\n  conversation load --target ADDRESS --cwd PATH --access write-restricted|workspace-write [--operation-id UUID] [--generation JSON] --json\n  conversation resume --target ADDRESS --cwd PATH --access write-restricted|workspace-write [--operation-id UUID] [--generation JSON] --json\n  conversation close --target ADDRESS [--operation-id UUID] [--generation JSON] --json\n  conversation reopen --target ADDRESS [--operation-id UUID] [--generation JSON] --json\n  conversation cancel --target ADDRESS --target-operation-id UUID [--operation-id UUID] [--generation JSON] --json\n  conversation operation show|wait|reconcile --operation-id UUID --json\n  sessions list --endpoint ID --view stored|loaded|active --cwd PATH|--checkout PATH|--repo PATH|--any [--source interactive|subagents|all] --json\n  events listen --endpoint ID --session ID --attach [--timeout-seconds 60]\n  whoami [--json] (this agent's session from SWITCHBOARD_SESSION_ID, CODEX_THREAD_ID, CLAUDE_CODE_SESSION_ID, CURSOR_CONVERSATION_ID or ANTIGRAVITY_CONVERSATION_ID)\n  endpoints list --json [--service-directory PATH]\n  session inspect --endpoint ID --session ID --json\n  session rename --endpoint ID --session ID --name TEXT --json\n  turn interrupt --endpoint ID --session ID --turn ID --json\n  native --endpoint ID\n  acp --endpoint ID\n  skill status [--json] | setup | remove | show SKILL [REFERENCE] (the Router's skills in Claude, Codex, Antigravity and Cursor)\n",
        agent_session_inventory::sessions::command_help("agent-collaboration")
    );
    let mut help = help.replace(
        "  events listen --endpoint ID --session ID --attach [--timeout-seconds 60]\n",
        "  events listen --endpoint ID --session ID --attach [--timeout-seconds 60]\n  events observe --endpoint ID --session ID --attach [--timeout-seconds 60] [--max-events 256] [--max-bytes 262144] [--after-sequence N --epoch N]\n",
    );
    help.push_str(
        collaboration_client::switchboard_coordination_ports::message_tools::MESSAGE_CLI_HELP,
    );
    help.push_str(
        collaboration_client::switchboard_coordination_ports::notice_tools::NOTICE_CLI_HELP,
    );
    help.push_str(collaboration_client::switchboard_coordination_ports::wake_tools::WAKE_CLI_HELP);
    help.push_str(
        collaboration_client::switchboard_coordination_ports::schedule_tools::SCHEDULE_CLI_HELP,
    );
    help.push_str(
        collaboration_client::switchboard_coordination_ports::keep_warm_tools::KEEP_WARM_CLI_HELP,
    );
    help.push_str(
        collaboration_client::switchboard_coordination_ports::approval_tools::APPROVAL_CLI_HELP,
    );
    help.push_str(
        collaboration_client::switchboard_workspace_ports::workspace_tools::WORKSPACE_CLI_HELP,
    );
    help
}

/// Usage for the standalone session picker executable.
#[must_use]
pub fn session_command_help() -> String {
    agent_session_inventory::sessions::command_help("agent-sessions")
}

mod caller_token;
mod rex_pane_commands;
pub use rex_pane_commands::{announce_rex_pane, named_router_root};
mod current_session_identity;
mod message_commands;
pub use message_commands::{is_message_command, run_message_command};
mod area_commands;
mod backlog_commands;
#[path = "board/board_commands.rs"]
mod board_commands;
mod deliverable_commands;
mod dependency_commands;
mod inbox_commands;
#[path = "board/initiative_commands.rs"]
mod initiative_commands;
mod issue_commands;
mod link_command;
mod link_command_groups;
mod link_command_runner;
mod list_page_arguments;
mod notice_commands;
mod post_commands;
mod project_commands;
mod reference_commands;
mod request_commands;
mod role_commands;
mod thread_commands;
mod work_status_argument;
mod work_trail_commands;
mod workspace_commands;
pub use link_command_groups::{is_link_command, run_link_command};
mod endpoint_commands;
mod permission_diagnostic_reporting;
pub use endpoint_commands::run_endpoint_command;
mod whoami_command;
pub use whoami_command::run_whoami_command;

mod native_stdio_bridge;
pub use native_stdio_bridge::run_native_command;
mod native_session_commands;
pub use native_session_commands::run_native_session_command;

mod event_commands;
pub use event_commands::run_event_command;

mod session_inventory_commands;
mod session_target_arguments;
pub use session_inventory_commands::run_session_inventory_command;

mod conversation_commands;
mod conversation_operation_commands;
mod conversation_settings_commands;
mod provider_conversation_commands;
pub use conversation_commands::run_conversation_command;

mod acp_stdio_bridge;
pub use acp_stdio_bridge::run_acp_command;

#[cfg(test)]
mod session_contract_tests;

mod automation_argument_feedback;
mod retired_command_groups;
pub use retired_command_groups::refuse_retired_command_group;
mod wake_commands;
pub use wake_commands::{is_wake_command, run_wake_command};
mod schedule_commands;
pub use schedule_commands::{is_schedule_command, run_schedule_command};
mod keep_warm_commands;
pub use keep_warm_commands::{is_keep_warm_command, run_keep_warm_command};
mod approval_commands;
pub use approval_commands::{is_approval_command, run_approval_command};
mod skill_command;
pub use skill_command::{is_skill_command, run_skill_command};
