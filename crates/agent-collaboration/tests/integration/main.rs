//! Original test roots retain their case namespaces.

#[cfg(all(target_os = "macos", debug_assertions))]
mod debug_signing;

#[path = "../automation_live_support/proof_context.rs"]
mod proof_context;

mod acp_bridge_command;
mod admission_overload_cli;
mod approval_unreadable_reply_cli;
mod automation_argument_errors;
mod caller_session_token_cli;
mod claude_background_cli;
mod conversation_argument_errors;
mod conversation_carriers;
mod conversation_create_target_machine_cli;
mod conversation_fault_entry_paths;
mod debug_luna_acceptance;
mod delivery_matrix_debug_acceptance;
mod endpoint_discovery_command;
mod event_observation_commands;
mod executable_contract;
mod native_bridge_command;
mod native_control_commands;
mod native_sandbox_access;
mod permission_diagnostics;
mod provider_conversation_cli;
mod provider_create_mode_cli;
mod provider_inventory_source_reads;
mod provider_load_error_e2e;
mod provider_observation_commands;
mod provider_session_list_cli;
mod provider_source_actions;
mod rex_pane_announcement_cli;
mod served_board_commands;
mod served_board_write_commands;
mod served_command_groups;
mod served_keep_warm_commands;
mod served_link_commands;
mod served_message_commands;
mod served_notice_commands;
mod served_outgoing_commands;
mod served_relation_write_commands;
mod served_schedule_commands;
mod served_thread_commands;
mod served_wake_commands;
mod skill_cli_contract;
mod skill_command;
mod whoami_dm_address;
mod whoami_machine_identity;
