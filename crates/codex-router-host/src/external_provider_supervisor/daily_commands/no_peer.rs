use super::*;
pub(super) struct NoPeer;
impl LiveSessions for NoPeer {
    fn is_running(&self, _: &SessionRef) -> bool {
        false
    }
}
impl LiveSessionOwnershipCheck for NoPeer {
    fn check<'a>(&'a self, _: &'a SessionRef) -> DeliveryFuture<'a, LiveSessionOwnership> {
        Box::pin(async { Ok(LiveSessionOwnership::NotLive) })
    }
}
