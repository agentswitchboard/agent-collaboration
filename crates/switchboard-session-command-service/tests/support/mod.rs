//! The command owner's test rig, the made-up agent and Central's stand-in, shared by the
//! integration and e2e aggregates. Each aggregate uses a different part of it.
#![allow(
    dead_code,
    reason = "shared by two test aggregates, each of which uses only part of the rig"
)]

pub mod authority_feed;
pub mod command_rig;
pub mod file_lock;
pub mod made_up_agent;
