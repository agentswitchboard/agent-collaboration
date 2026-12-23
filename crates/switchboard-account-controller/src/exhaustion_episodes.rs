use std::{collections::BTreeMap, sync::Mutex};
use switchboard_account_contracts::{
    AccountRouterHookEvent as Event, AccountRouterHookPort, AdapterPortError, ExhaustionEpisodeId,
    ExhaustionScope,
};

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum ExhaustionEpisodeState {
    #[default]
    Available,
    Exhausted {
        episode_id: ExhaustionEpisodeId,
        opened_at_ms: i64,
    },
}

#[derive(Default)]
pub(crate) struct ExhaustionEpisodeTracker {
    states: Mutex<BTreeMap<ExhaustionScope, ExhaustionEpisodeState>>,
}

// Roll back the edge on dispatch failure or cancellation, so the next check can retry.
struct Dispatch<'a> {
    tracker: &'a ExhaustionEpisodeTracker,
    scope: &'a ExhaustionScope,
    before: ExhaustionEpisodeState,
    committed: bool,
}
impl Drop for Dispatch<'_> {
    fn drop(&mut self) {
        if !self.committed
            && let Ok(mut states) = self.tracker.states.lock()
        {
            states.insert(self.scope.clone(), self.before);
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
        use ExhaustionEpisodeState::{Available, Exhausted};
        let (before, event) = {
            let mut states = self
                .states
                .lock()
                .map_err(|_| AdapterPortError::Unavailable)?;
            let state = states.entry(scope.clone()).or_default();
            let current = match *state {
                Available => None,
                Exhausted { episode_id, .. } => Some(episode_id),
            };
            let Some(event) = edge(current) else {
                return Ok(());
            };
            let before = *state;
            *state = match &event {
                Event::AllAccountsExhausted {
                    episode_id,
                    observed_at_ms,
                    ..
                } => Exhausted {
                    episode_id: *episode_id,
                    opened_at_ms: *observed_at_ms,
                },
                Event::PoolRecovered { .. } => Available,
                Event::SessionPinnedAccountExhausted { .. }
                | Event::AccountFailoverTriggered { .. } => {
                    return Err(AdapterPortError::NotSupported);
                }
            };
            (before, event)
        };
        let mut guard = Dispatch {
            tracker: self,
            scope,
            before,
            committed: false,
        };
        hooks.emit(event).await?;
        guard.committed = true;
        Ok(())
    }
}
