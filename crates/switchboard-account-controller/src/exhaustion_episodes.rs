use std::{collections::BTreeMap, sync::Mutex};
use switchboard_account_contracts::{
    AccountRouterHookEvent as Event, AccountRouterHookPort, AdapterPortError, ExhaustionEpisodeId,
    ExhaustionEpisodeStateTag as Tag, ExhaustionScope,
};
use switchboard_account_machines::{
    ExhaustionEpisode, ExhaustionEpisodeEvent as Action, ExhaustionEpisodeMachine as Machine,
    ExhaustionEpisodeState as State,
};

#[derive(Default)]
pub(crate) struct ExhaustionEpisodeTracker {
    states: Mutex<BTreeMap<ExhaustionScope, State>>,
}

// Only the dispatch that reserved an edge may settle it. No lock spans the hook.
struct Dispatch<'a> {
    tracker: &'a ExhaustionEpisodeTracker,
    scope: &'a ExhaustionScope,
    pending: State,
    abort: Option<Action>,
}
impl Dispatch<'_> {
    fn settle(&self, action: Action) -> Result<(), AdapterPortError> {
        let mut states = self
            .tracker
            .states
            .lock()
            .map_err(|_| AdapterPortError::Unavailable)?;
        let state = states
            .get_mut(self.scope)
            .filter(|s| **s == self.pending)
            .ok_or(AdapterPortError::Unavailable)?;
        *state = Machine::next_dispatch_state(state, action)
            .map_err(|_| AdapterPortError::NotSupported)?
            .ok_or(AdapterPortError::NotSupported)?;
        Ok(())
    }
}
impl Drop for Dispatch<'_> {
    fn drop(&mut self) {
        if let Some(abort) = self.abort.take() {
            let _ = self.settle(abort);
        }
    }
}

impl ExhaustionEpisodeTracker {
    pub(crate) fn state_tag(&self, scope: &ExhaustionScope) -> Tag {
        self.states
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(scope)
            .map_or(Tag::Available, State::tag)
    }

    pub(crate) async fn dispatch(
        &self,
        scope: &ExhaustionScope,
        hooks: &impl AccountRouterHookPort,
        edge: impl Fn(Option<ExhaustionEpisodeId>) -> Result<Option<Event>, AdapterPortError>,
    ) -> Result<(), AdapterPortError> {
        let (mut guard, event, confirm) = {
            let mut states = self
                .states
                .lock()
                .map_err(|_| AdapterPortError::Unavailable)?;
            let state = states.entry(scope.clone()).or_default();
            // Avoid calling the event factory (which consumes entropy) on a busy edge.
            let current = match *state {
                State::Available | State::RetryOpening(_) => None,
                State::Exhausted(ep) => Some(ep.episode_id),
                State::Opening(_) | State::ClosingFromRetry(_) | State::ClosingFromExhausted(_) => {
                    return Ok(());
                }
            };
            let mut event = if let Some(event) = edge(current)? {
                event
            } else if let State::RetryOpening(ep) = *state {
                // A partial delivery must also be closed on recovery.
                let Some(recovery) = edge(Some(ep.episode_id))? else {
                    return Ok(());
                };
                recovery
            } else {
                return Ok(());
            };
            let (begin, confirm, abort) = match &event {
                Event::AllAccountsExhausted {
                    episode_id,
                    observed_at_ms,
                    ..
                } => (
                    Action::BeginOpen(ExhaustionEpisode {
                        episode_id: *episode_id,
                        opened_at_ms: *observed_at_ms,
                    }),
                    Action::ConfirmOpen,
                    Action::AbortOpen,
                ),
                Event::PoolRecovered { episode_id, .. } => (
                    Action::BeginClose {
                        episode_id: *episode_id,
                    },
                    Action::ConfirmClose,
                    Action::AbortClose,
                ),
                Event::AccountNeedsSignIn { .. }
                | Event::AccountSignedIn { .. }
                | Event::AccountFailoverTriggered { .. }
                | Event::SessionPinnedAccountExhausted { .. } => {
                    return Err(AdapterPortError::NotSupported);
                }
            };
            let Some(pending) = Machine::next_dispatch_state(state, begin)
                .map_err(|_| AdapterPortError::NotSupported)?
            else {
                return Ok(());
            };
            if let (
                State::Opening(ep),
                Event::AllAccountsExhausted {
                    episode_id,
                    observed_at_ms,
                    ..
                },
            ) = (pending, &mut event)
            {
                *episode_id = ep.episode_id;
                *observed_at_ms = ep.opened_at_ms;
            }
            *state = pending;
            (
                Dispatch {
                    tracker: self,
                    scope,
                    pending,
                    abort: Some(abort),
                },
                event,
                confirm,
            )
        };
        debug_assert_eq!(self.state_tag(scope), guard.pending.tag());
        hooks.emit(event).await?;
        guard.settle(confirm)?;
        guard.abort = None;
        Ok(())
    }
}

#[cfg(test)]
#[path = "exhaustion_episodes_test.rs"]
mod tests;
