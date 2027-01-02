//! The command owner's public port, driven directly over a real session log writer and a
//! made-up agent.
#![expect(
    clippy::expect_used,
    clippy::panic,
    reason = "integration checks fail immediately on an unexpected reply or an unreadable store"
)]

#[path = "../support/mod.rs"]
mod support;

mod attachment_history;
mod b1_b2_prompt_message;
mod bounded_prompt_pages;
mod d35_r70_restarted_queue;
mod d41_r75_recording_behind;
mod daily_commands;
mod daily_refusals;
mod fork_reasons;
mod queue_hold_steps;
mod r60_at_most_once;
mod r60_r69_stage_admission;
mod r62_seen_at_agent;
mod r64_fresh_idle_state;
mod r64_r65_r74_verbs;
mod r66_r67_queue;
mod r67_r66_bodies_and_bytes;
mod r68_interrupt;
mod r68_r70_at_effect;
mod r70_permission;
mod r75_r76_actions;
mod r75_title_upgrade;
mod r78_r79_bodies;
mod saved_lifecycle;
mod turn_watch_recovery;
mod v30_races_hegel;
mod v31_status_no_effect;
mod waiting_reasons;
