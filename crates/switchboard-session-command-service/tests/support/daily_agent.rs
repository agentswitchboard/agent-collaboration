use super::{CommandRefusalCode, Mutex};
#[derive(Default)]
pub struct DailyCommands {
    pub unknown_capabilities: std::sync::atomic::AtomicBool,
    pub close: Mutex<Option<switchboard_session_command_service::ControlOutcome>>,
    pub compact_refusal: Mutex<Option<CommandRefusalCode>>,
    pub compact: std::sync::atomic::AtomicUsize,
}
