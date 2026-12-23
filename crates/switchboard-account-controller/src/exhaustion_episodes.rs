use std::{collections::BTreeMap, sync::Mutex};
use switchboard_account_contracts::{
    AccountRouterHookEvent as Event, AccountRouterHookPort, AdapterPortError, ExhaustionEpisodeId,
    ExhaustionScope,
};

#[derive(Clone, Copy, PartialEq, Eq)]
struct Episode {
    episode_id: ExhaustionEpisodeId,
    opened_at_ms: i64,
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum ExhaustionEpisodeState {
    #[default]
    Available,
    Opening(Episode),
    Exhausted(Episode),
    Closing(Episode),
}

#[derive(Default)]
pub(crate) struct ExhaustionEpisodeTracker {
    states: Mutex<BTreeMap<ExhaustionScope, ExhaustionEpisodeState>>,
}

// Only the dispatch that reserved this edge can settle it. Cancellation and
// failure restore the previous state so a subsequent check can retry.
struct Dispatch<'a> {
    tracker: &'a ExhaustionEpisodeTracker,
    scope: &'a ExhaustionScope,
    pending: ExhaustionEpisodeState,
    on_drop: ExhaustionEpisodeState,
}
impl Drop for Dispatch<'_> {
    fn drop(&mut self) {
        if let Ok(mut states) = self.tracker.states.lock()
            && let Some(state) = states.get_mut(self.scope)
            && *state == self.pending
        {
            *state = self.on_drop;
        }
    }
}

impl ExhaustionEpisodeTracker {
    pub(crate) async fn dispatch(
        &self,
        scope: &ExhaustionScope,
        hooks: &impl AccountRouterHookPort,
        edge: impl FnOnce(Option<ExhaustionEpisodeId>) -> Option<Event>,
    ) -> Result<(), AdapterPortError> {
        use ExhaustionEpisodeState::{Available, Closing, Exhausted, Opening};
        let (mut guard, event, delivered) = {
            let mut states = self
                .states
                .lock()
                .map_err(|_| AdapterPortError::Unavailable)?;
            let state = states.entry(scope.clone()).or_default();
            let current = match *state {
                Available => None,
                Exhausted(episode) => Some(episode.episode_id),
                Opening(_) | Closing(_) => return Ok(()),
            };
            let Some(event) = edge(current) else {
                return Ok(());
            };
            let (pending, delivered) = match &event {
                Event::AllAccountsExhausted {
                    episode_id,
                    observed_at_ms,
                    ..
                } if *state == Available => {
                    let episode = Episode {
                        episode_id: *episode_id,
                        opened_at_ms: *observed_at_ms,
                    };
                    (Opening(episode), Exhausted(episode))
                }
                Event::PoolRecovered { episode_id, .. } => {
                    let Exhausted(episode) = *state else {
                        return Err(AdapterPortError::NotSupported);
                    };
                    if episode.episode_id != *episode_id {
                        return Err(AdapterPortError::NotSupported);
                    }
                    (Closing(episode), Available)
                }
                Event::AllAccountsExhausted { .. }
                | Event::SessionPinnedAccountExhausted { .. }
                | Event::AccountFailoverTriggered { .. } => {
                    return Err(AdapterPortError::NotSupported);
                }
            };
            let guard = Dispatch {
                tracker: self,
                scope,
                pending,
                on_drop: *state,
            };
            *state = pending;
            (guard, event, delivered)
        };
        hooks.emit(event).await?;
        guard.on_drop = delivered;
        Ok(())
    }
}
