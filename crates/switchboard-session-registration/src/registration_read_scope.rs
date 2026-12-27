//! Keep the registered read predicate live even while recovery waits for a Central reply.
use super::{ProviderSessionRegistration, attachment_uses_link};
use switchboard_message_system::RegisteredLinkWatcher;
use switchboard_session_store::ReadScopeNotifier;
use tokio_util::{sync::CancellationToken, task::TaskTracker};

impl ProviderSessionRegistration {
    /// Returns true while startup read custody is still validating `session_id`'s persisted
    /// registration binding against Central. Callers awaiting this subscribe to
    /// `ProviderOperationStore::subscribe_read_scope_changes()`.
    #[must_use]
    pub fn is_session_waiting_for_startup_read_custody(&self, session_id: &str) -> bool {
        self.read_custody.is_session_waiting(session_id)
    }

    pub(super) async fn install_read_scope(&self) -> ReadScopeNotifier {
        let mut store = self.store.lock().await;
        let calls = self.calls.clone();
        let read_custody = self.read_custody.clone();
        let notifier = store.restrict_registered_reads(move |target, attachment| {
            read_custody.allows(target)
                && calls
                    .registered_link()
                    .is_ok_and(|link| attachment_uses_link(attachment, &link))
        });
        self.read_custody.attach_notifier(notifier.clone());
        notifier
    }

    pub(super) fn forward_link_changes(
        &self,
        mut link_watcher: RegisteredLinkWatcher,
        scope_notifier: ReadScopeNotifier,
        forward_stop: CancellationToken,
        tasks: &TaskTracker,
    ) {
        #[cfg(any(test, feature = "test-support"))]
        let before_forwarder_loop = self.before_forwarder_loop.clone();
        tasks.spawn(async move {
            #[cfg(any(test, feature = "test-support"))]
            before_forwarder_loop.reached().await;
            loop {
                tokio::select! {
                    biased;
                    () = forward_stop.cancelled() => break,
                    changed = link_watcher.changed() => {
                        if changed.is_err() {
                            break;
                        }
                        // A commit can expose an intermediate link even if the
                        // lane returned to its original state before this wake.
                        scope_notifier.notify();
                    }
                }
            }
        });
    }
}
