//! The Router's servers, commands and permission rules in the settings of Claude, Codex and
//! Antigravity. One owner for the names; no file is read or written here.

mod antigravity;
mod claude;
mod codex;
mod commands;
mod router_descent;
mod router_servers;
pub use router_descent::{RouterDescent, RunningProgram, router_descent};
mod settings_rules;

pub use antigravity::{
    allow_in_antigravity_chat, allow_in_antigravity_session, antigravity_chat_rules,
    antigravity_rule_is_restricted, antigravity_server, antigravity_session_tool_name,
    antigravity_settings_restrict, antigravity_tool_name,
};
pub use claude::{
    allow_in_claude, claude_rule_is_restricted, claude_rules, claude_server, claude_tool_name,
    restrict_session_servers_in_claude,
};
pub use codex::{
    CODEX_RULES_FILE, codex_rules, codex_server, codex_thread_servers, codex_tool_name,
    place_plain_codex_servers,
};
pub use commands::ALLOWED_COMMANDS;
pub use router_servers::{
    CONNECTORS_SERVER, PlainServer, RouterEndpoints, RouterTools, drop_router_servers,
    is_antigravity_mcp_cache, is_router_address_of_this_mac, is_router_server, json_server_url,
};
pub use settings_rules::{UnexpectedShape, settings_rules};

/// No program offers a tool whose full name is longer. Antigravity drops it without a word.
pub const LONGEST_TOOL_NAME: usize = 64;

#[cfg(test)]
mod properties_test;
