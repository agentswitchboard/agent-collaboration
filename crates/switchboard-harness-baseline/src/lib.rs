//! The Router's servers, commands and permission rules in the settings of Claude, Codex and
//! Antigravity. One owner for the names; no file is read or written here.

mod antigravity;
mod claude;
mod codex;
mod commands;
mod router_servers;
mod settings_rules;

pub use antigravity::{
    allow_in_antigravity_chat, allow_in_antigravity_session, antigravity_session_tool_name,
    antigravity_settings_restrict, antigravity_tool_name,
};
pub use claude::{allow_in_claude, claude_tool_name};
pub use codex::{
    CODEX_RULES_FILE, codex_rules, codex_tool_name, place_plain_codex_servers,
    plain_codex_servers_off, run_without_asking,
};
pub use commands::ALLOWED_COMMANDS;
pub use router_servers::{
    CONNECTORS_SERVER, RouterEndpoints, RouterTools, drop_router_servers, is_antigravity_mcp_cache,
    is_router_server,
};
pub use settings_rules::UnexpectedShape;

/// No program offers a tool whose full name is longer. Antigravity drops it without a word.
pub const LONGEST_TOOL_NAME: usize = 64;

#[cfg(test)]
mod properties_test;
