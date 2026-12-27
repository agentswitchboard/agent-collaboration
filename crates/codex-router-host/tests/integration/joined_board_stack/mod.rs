//! The joined real stack behind the board tools (B2/B3): real Tokio Central, one enrolled
//! Mac's real message system and SQLite outbox, the link tools over its front inside a real
//! collaboration application, and the served API reached through `CollaborationClient`, the
//! CLI's own library, on `/mcp/workspace`. One manual clock drives every case; nothing sleeps.
//!
//! A sent write whose answer is lost (`NotConfirmedWithin15Minutes`) is not driven here: the
//! real loopback link has no seam that holds an answer. The simulated link's
//! `cutoff_cases::held_second_reply_crosses_cutoff_without_changing_how_either_answer_is_read`
//! covers it.
#![expect(
    clippy::panic,
    clippy::unwrap_used,
    reason = "a journey reports the exact unexpected tool or wire outcome"
)]

mod board_notice_case;
mod board_notice_o2_case;
mod board_tools_case;
mod board_writes_case;
mod cli_parity_support;
mod del04_cli_mcp_parity_case;
mod del05_backlog_reference_cli_mcp_parity_case;
mod del05_board_writes_cli_mcp_parity_case;
mod del05_role_dependency_cli_mcp_parity_case;
mod inbox_scopes_case;
mod offline_post_case;
mod outbox_overlay_case;
mod refused_write_case;
mod relation_writes_case;
mod stack_fixture;
pub(crate) use stack_fixture::wait_mac_link_at_rest;
mod three_endpoint_inventory_case;
mod unsent_write_case;
