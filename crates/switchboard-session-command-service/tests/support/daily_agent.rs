use super::{CommandRefusalCode, Mutex};
#[derive(Default)]
pub struct DailyCommands {
    /// Lose the next control, compact or fork reply before or after the effect.
    pub lose_reply: Mutex<Option<bool>>,
    pub controls: std::sync::atomic::AtomicUsize,
    pub detached_children: Mutex<Vec<workspace_ids::SessionId>>,
    pub unknown_capabilities: std::sync::atomic::AtomicBool,
    pub close: Mutex<Option<switchboard_session_command_service::ControlOutcome>>,
    pub compact_refusal: Mutex<Option<CommandRefusalCode>>,
    pub compact: std::sync::atomic::AtomicUsize,
}
