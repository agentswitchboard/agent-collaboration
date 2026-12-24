use super::{Arc, CallHold, CommandRefusalCode, Mutex, Ordering, PoisonError, PortCall};
#[derive(Default)]
pub struct DailyCommands {
    pub close: Mutex<Option<switchboard_session_command_service::CloseOutcome>>,
    pub compact_refusal: Mutex<Option<CommandRefusalCode>>,
    pub compact: std::sync::atomic::AtomicUsize,
    pub side: std::sync::atomic::AtomicUsize,
    pub dropped: std::sync::atomic::AtomicUsize,
    pub hold: Mutex<Option<Arc<CallHold>>>,
}
pub(super) struct Chat(pub(super) Arc<DailyCommands>, pub(super) usize);
impl Drop for Chat {
    fn drop(&mut self) {
        self.0.dropped.fetch_add(1, Ordering::SeqCst);
    }
}
impl switchboard_session_command_service::SideSession for Chat {
    fn ask(&mut self, text: String) -> PortCall<'_, Option<String>> {
        Box::pin(async move {
            self.0.side.fetch_add(1, Ordering::SeqCst);
            let hold = self
                .0
                .hold
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take();
            if let Some(hold) = hold {
                hold.hold().await
            }
            self.1 += 1;
            Some(format!(
                "private answer {}: {}",
                self.1,
                text.lines().last()?
            ))
        })
    }
}
