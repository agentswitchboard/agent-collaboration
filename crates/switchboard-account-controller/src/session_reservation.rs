//! Reserved load: who holds a profile's capacity, and what a selection may settle.
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};
use switchboard_account_contracts::{
    AccountProfileId, ExhaustionScope, HarnessAuthMethod, ReservationId,
};
use switchboard_account_machines::{ReservationBook, WeightedDeficitSelector};

#[derive(Default)]
pub(crate) struct Balancer {
    pub(crate) book: ReservationBook,
    pub(crate) selectors: BTreeMap<ExhaustionScope, WeightedDeficitSelector>,
    /// The profile each pool's last load-bearing selection chose: what the next
    /// one fails over from.
    pub(crate) last_selected: BTreeMap<ExhaustionScope, AccountProfileId>,
}
pub(crate) type SharedBalancer = Arc<Mutex<Balancer>>;

#[must_use = "hold the reservation while the session is active"]
pub struct ReservationGuard {
    pub(crate) balancer: SharedBalancer,
    pub(crate) id: Option<ReservationId>,
}
impl Drop for ReservationGuard {
    fn drop(&mut self) {
        if let Some(id) = self.id
            && let Ok(mut balancer) = self.balancer.lock()
        {
            balancer.book.release(id);
        }
    }
}

/// One selection waiting for the session it was made for. It is spent by
/// `AccountController::pin_created_session`; dropped unspent, it releases its load.
/// Only the controller that selected it, for the same pool and person, settles it,
/// and always onto the profile it selected.
#[must_use = "settle the selection onto the created session"]
pub struct PendingSessionReservation {
    pub(crate) scope: ExhaustionScope,
    pub(crate) auth_method: HarnessAuthMethod,
    pub(crate) profile_id: AccountProfileId,
    pub(crate) guard: ReservationGuard,
}
impl PendingSessionReservation {
    /// The selected profile: the one whose worker must create the session.
    pub fn profile_id(&self) -> AccountProfileId {
        self.profile_id
    }
    /// Whether `balancer`'s controller made this selection.
    pub(crate) fn belongs_to(&self, balancer: &SharedBalancer) -> bool {
        Arc::ptr_eq(&self.guard.balancer, balancer)
    }
}
