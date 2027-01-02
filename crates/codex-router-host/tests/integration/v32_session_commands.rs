//! `session-stream/V32` through the composed Host: the production command owner
//! (`compose_session_commands`) over the real Host adapter, a real `ExternalProviderSupervisor`
//! whose hub writes the one session log, and scripted ACP fixture agents that steer by a
//! `_session/steering` call, by a concurrent `session/prompt`, or not at all, or that hold their
//! output and echo the prompt back. Time advances only on the injected clock.

mod actions;
mod agent_output;
mod commands;
mod earlier_run_queue;
mod fixture_agent;
mod outside_stops;
mod prompts;
mod queue;
mod rig;
mod sender_identity;
mod steering;
mod turn_end_recovery;
