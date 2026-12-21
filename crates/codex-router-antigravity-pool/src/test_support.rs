//! Observations for generated histories, unavailable in production builds.
use super::{AntigravityAccountPool, ModelFamily, lock};
pub use codex_router_selection::antigravity_account_selection::Capacity;
use uuid::Uuid;

impl AntigravityAccountPool {
    pub fn slot_state(&self, id: Uuid) -> Option<super::AccountSlotState> {
        lock(&self.state)
            .profiles
            .get(&id)
            .map(|profile| profile.slot)
    }

    pub fn active_reservations(&self) -> usize {
        lock(&self.state)
            .profiles
            .values()
            .filter(|h| h.creating)
            .count()
    }
    pub fn active_mark(&self, id: Uuid, family: ModelFamily) -> bool {
        let now = self.clock.utc_now();
        lock(&self.state)
            .profiles
            .get(&id)
            .and_then(|h| h.marks.get(&family))
            .is_some_and(|mark| !mark.expired(now))
    }

    pub fn deliver_fixture_usage(
        &self,
        id: Uuid,
        read_at: chrono::DateTime<chrono::Utc>,
        report: acp_provider_adapters::antigravity_profile_adapter::Usage,
    ) {
        self.record_usage(id, read_at, Some(report));
    }

    pub fn observed_capacity(&self, id: Uuid, family: ModelFamily) -> Capacity {
        let state = lock(&self.state);
        let profile = state.profiles.get(&id);
        super::family_capacity(
            profile.and_then(|p| p.snapshot.as_ref()),
            profile.and_then(|p| p.marks.get(&family)).copied(),
            family,
            self.clock.utc_now(),
        )
    }
}
