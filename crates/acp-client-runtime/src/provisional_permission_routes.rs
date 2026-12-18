//! Matches permission requests during managed ACP creation before Host adoption.

use std::sync::{Arc, Mutex};
use switchboard_harness_shared_mechanics::opening::{OpeningInstance, OpeningOffer};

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
#[path = "provisional_permission_routes_test.rs"]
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
