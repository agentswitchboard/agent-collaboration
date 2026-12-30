//! Subscribe before checking activation so a concurrent restore replay cannot be missed.
use switchboard_session_events::ProviderSessionEventHub;

pub(super) async fn await_restore_projection(
    hub: &ProviderSessionEventHub,
    session: &message_board::SessionRef,
) -> Option<()> {
    loop {
        let mut watch = hub.attach_or_prepare_live(session.clone()).await.ok()?;
        if hub.live_state(session).await != Some(session_event_model::SessionState::Unloaded) {
            return Some(());
        }
        let _ = watch.receiver.recv().await;
    }
}
