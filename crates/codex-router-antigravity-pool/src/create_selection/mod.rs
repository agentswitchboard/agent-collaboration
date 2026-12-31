//! FIFO admission is per model family. Only active probe rounds share a lock.
use super::{
    AccountReservationGuard, AccountSlotState, AntigravityAccountPool, ModelFamily, PoolError,
    UNBOUND_DOOR_EPOCH, lock,
};
use codex_router_selection::antigravity_account_selection::{
    AccountEligibility, Candidate, SelectionError, family_capacity, select_antigravity_account,
};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

impl AntigravityAccountPool {
    fn selection_turn(&self, family: ModelFamily) -> &tokio::sync::Mutex<()> {
        match family {
            ModelFamily::Gemini => &self.gemini_selection_turn,
            ModelFamily::ThirdParty => &self.third_party_selection_turn,
        }
    }

    /// Tokio's FIFO lock removes cancelled tickets and hands off on guard drop.
    /// The timeout covers queueing, revalidation and any number of releases.
    pub async fn select_and_reserve_waiting(
        self: &Arc<Self>,
        family: ModelFamily,
        wait_budget: Duration,
    ) -> Result<AccountReservationGuard, PoolError> {
        let deadline = self.clock.monotonic_now().after(wait_budget);
        let reserve = async {
            let _turn = self.selection_turn(family).lock().await;
            loop {
                let released = self.create_released.notified();
                tokio::pin!(released);
                released.as_mut().enable();
                match self.select_and_reserve(family).await {
                    Err(PoolError::Busy) => released.await,
                    result => return result,
                }
            }
        };
        tokio::select! {
            biased;
            () = self.wait_endpoint_retired() => Err(PoolError::EndpointRetired),
            () = self.clock.sleep_until(deadline) => Err(PoolError::Busy),
            result = reserve => result,
        }
    }

    pub async fn select_and_reserve(
        self: &Arc<Self>,
        family: ModelFamily,
    ) -> Result<AccountReservationGuard, PoolError> {
        // Also protect callers doing a single selection outside the wait queue.
        let _selection = self.probe_round.lock().await;
        // Idle profiles can only increase during this round. Collect a fresh
        // lease for each one that was released while another probe was running.
        let mut results = std::collections::BTreeMap::new();
        let mut state = loop {
            let idle = {
                let state = lock(&self.state);
                if self.is_endpoint_retired() {
                    return Err(PoolError::EndpointRetired);
                }
                let idle = state
                    .profiles
                    .iter()
                    .filter_map(|(&id, health)| {
                        (!health.creating && !results.contains_key(&id)).then_some(id)
                    })
                    .collect::<Vec<_>>();
                if idle.is_empty() {
                    break state;
                }
                idle
            };
            let probes = idle
                .into_iter()
                .map(|id| async move { (id, self.probe_account(id, Some(family)).await) });
            results.extend(futures_util::future::join_all(probes).await);
        };
        let mut leases = std::collections::BTreeMap::new();
        let mut failures = Vec::new();
        for (id, result) in results {
            match result {
                Ok(lease) => {
                    leases.insert(id, lease);
                }
                Err(error) => failures.push((
                    id,
                    format!("{} ({error})", self.account(id)?.label.as_str()),
                )),
            }
        }
        let now = self.clock.utc_now();
        let candidates = state
            .profiles
            .iter()
            .filter_map(|(&id, health)| {
                let lease = leases.get(&id);
                if !health.creating && lease.is_none() {
                    return None;
                }
                let capacity = family_capacity(
                    health.snapshot.as_ref(),
                    health.marks.get(&family).copied(),
                    family,
                    now,
                );
                Some(Candidate {
                    account_id: id,
                    eligibility: match health.slot {
                        AccountSlotState::Retired { revision, .. }
                            if lease.is_some_and(|lease| lease.revision > revision) =>
                        {
                            AccountEligibility::Available(capacity)
                        }
                        AccountSlotState::Retired { .. }
                        | AccountSlotState::Live {
                            door_epoch: UNBOUND_DOOR_EPOCH,
                            ..
                        } => AccountEligibility::RuntimeUnavailable,
                        AccountSlotState::Live { .. } | AccountSlotState::Replacing { .. } => {
                            AccountEligibility::Available(capacity)
                        }
                    },
                    live_sessions: health.live.len(),
                    create_in_flight: health.creating,
                })
            })
            .collect::<Vec<_>>();
        let id = match select_antigravity_account(&candidates) {
            Ok(id) => id,
            Err(SelectionError::AllEligibleAccountsCreating) => return Err(PoolError::Busy),
            Err(SelectionError::NoEligibleAccount(reasons)) => {
                for (id, reason) in reasons {
                    failures.push((
                        id,
                        format!("{} ({reason:?})", self.account(id)?.label.as_str()),
                    ));
                }
                failures.sort_unstable_by_key(|(id, _)| *id);
                let reasons = failures
                    .into_iter()
                    .map(|(_, reason)| reason)
                    .collect::<Vec<_>>();
                return Err(PoolError::NoEligible(reasons.join(", ")));
            }
        };
        let lease = leases.remove(&id).ok_or(PoolError::Unavailable)?;
        state
            .profiles
            .get_mut(&id)
            .ok_or(PoolError::Unavailable)?
            .creating = true;
        Ok(AccountReservationGuard {
            pool: self.clone(),
            id,
            lease,
            session: Mutex::default(),
            survived: Default::default(),
        })
    }
}
