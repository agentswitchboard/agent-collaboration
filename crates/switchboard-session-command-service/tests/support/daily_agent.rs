use super::{CommandRefusalCode, Mutex};
#[derive(Default)]
pub struct DailyCommands {
    pub close: Mutex<Option<switchboard_session_command_service::CloseOutcome>>,
    pub compact_refusal: Mutex<Option<CommandRefusalCode>>,
    pub compact: std::sync::atomic::AtomicUsize,
}
