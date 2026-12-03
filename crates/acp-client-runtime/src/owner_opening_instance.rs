//! Identity and dispatch custody shared by an opening and its exact effects.

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU8, Ordering},
};

/// Tracks admitted managed opens before Host adoption.
/// These matches can explain a refusal without installing a callback route.
#[derive(Default)]
pub(crate) struct ProvisionalPermissionRoutes(
    Mutex<Vec<(OpeningInstance, ProvisionalPermissionPhase)>>,
);

enum ProvisionalPermissionPhase {
    AwaitingIdentity(OpeningOffer),
    Identified(String),
}

pub(crate) struct ProvisionalPermissionRoute {
    routes: Arc<ProvisionalPermissionRoutes>,
    instance: OpeningInstance,
}

impl ProvisionalPermissionRoutes {
    pub(crate) fn start(
        self: &Arc<Self>,
        instance: &OpeningInstance,
        offer: &OpeningOffer,
    ) -> ProvisionalPermissionRoute {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push((
                instance.clone(),
                ProvisionalPermissionPhase::AwaitingIdentity(offer.clone()),
            ));
        ProvisionalPermissionRoute {
            routes: Arc::clone(self),
            instance: instance.clone(),
        }
    }

    pub(crate) fn is_provisional(&self, session: &str) -> bool {
        let routes = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut identified = routes.iter().filter(|(_, phase)| {
            matches!(phase, ProvisionalPermissionPhase::Identified(provider_id) if provider_id == session)
        });
        if identified.next().is_some() {
            return identified.next().is_none();
        }
        routes.iter().filter(|(_, phase)| {
            matches!(phase, ProvisionalPermissionPhase::AwaitingIdentity(offer) if offer.is_taken())
        }).take(2).count() == 1
    }
}

#[cfg(test)]
#[path = "owner_opening_instance_test.rs"]
mod tests;

impl ProvisionalPermissionRoute {
    pub(crate) fn identify(&self, provider_id: String) {
        if let Some((_, phase)) = self
            .routes
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter_mut()
            .find(|(instance, _)| instance.is_same_as(&self.instance))
        {
            *phase = ProvisionalPermissionPhase::Identified(provider_id);
        }
    }
}

impl Drop for ProvisionalPermissionRoute {
    fn drop(&mut self) {
        self.routes
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .retain(|(instance, _)| !instance.is_same_as(&self.instance));
    }
}

#[derive(Clone, Default)]
pub(crate) struct OpeningInstance(Arc<()>);

impl OpeningInstance {
    pub(crate) fn is_same_as(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// The ordered writer and local retirement compete for one offer. Taking it
/// requires a reserved writer slot so a taken claim cannot later mean Full.
#[derive(Clone, Default)]
pub(crate) struct OpeningOffer(Arc<AtomicU8>);

const UNCLAIMED: u8 = 0;
const TAKEN: u8 = 1;
const WITHDRAWN: u8 = 2;

impl OpeningOffer {
    pub(crate) fn is_same_as(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
    pub(crate) fn take(&self) -> bool {
        self.0
            .compare_exchange(UNCLAIMED, TAKEN, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }

    fn is_taken(&self) -> bool {
        self.0.load(Ordering::Acquire) == TAKEN
    }

    /// Withdraw an untaken offer and report whether the writer took it first.
    pub(crate) fn was_taken_or_withdraw(&self) -> bool {
        self.0
            .compare_exchange(UNCLAIMED, WITHDRAWN, Ordering::AcqRel, Ordering::Acquire)
            == Err(TAKEN)
    }
}
