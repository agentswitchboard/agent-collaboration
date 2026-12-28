#![expect(
    clippy::expect_used,
    reason = "A broken test fixture must fail the calling test"
)]
use super::{
    Arc, CancellationToken, SessionOwnerAddress, SessionOwnerDoor, SessionOwnerRegistry,
    SessionOwnerStorage, SessionRef, watch,
};
impl SessionOwnerDoor {
    pub fn registry_for_test(&self) -> &SessionOwnerRegistry {
        &self.registry
    }

    pub fn remove_address_for_test(&self, target: &SessionRef) -> Arc<SessionOwnerAddress> {
        self.sessions
            .lock()
            .expect("owner directory")
            .remove(target)
            .expect("registered owner")
    }
}

impl SessionOwnerAddress {
    pub async fn drain_events_for_test(&self) {
        self.owner.handle.drain_events_for_test().await;
    }

    pub fn abort_registered_task_for_test(&self) {
        self.task_abort.get().expect("registered task").abort();
    }
    pub fn publications_settled_for_test(&self) -> bool {
        self.deliveries.is_empty() && self.saves.status().unsaved == 0
    }
    pub fn save_status_for_test(&self) -> switchboard_session_events::SaveStatus {
        self.saves.status()
    }

    pub fn registered_for_test(&self) -> &super::RegisteredOwner {
        &self.owner
    }

    pub fn calls_for_test(&self) -> &super::SessionOwnerCalls {
        &self.calls
    }

    #[cfg(debug_assertions)]
    pub fn recovery_storage_for_test(&self) -> &SessionOwnerStorage {
        &self.storage
    }
}

impl SessionOwnerDoor {
    pub fn spawn_observer_for_test(&self, observer: impl Future<Output = ()> + Send + 'static) {
        self.tasks.spawn(observer);
    }
    pub fn observer_updates_for_test(&self) -> watch::Receiver<u64> {
        self.observer_installed.subscribe()
    }
    pub fn shutdown_token_for_test(&self) -> CancellationToken {
        self.shutdown.clone()
    }
    pub fn intake_ended_token_for_test(&self) -> CancellationToken {
        self.intake_ended.clone()
    }
}
