//! The Router's own user message for a prompt it sent, placed by the hub (B1).
//!
//! The hub's typed view is the one allocator of item places per session (session-stream
//! D25, R24, M12). The command owner saves the message it sent at the place the hub gives it
//! here; the hub never saves it. The agent later echoes the same text back; that echo is bound
//! to the Router's item rather than placed again.

use std::collections::VecDeque;

use message_board::SessionRef;
use switchboard_session_payloads::{
    BoundedText, FirstSeenAtMs, ItemId, ItemOrder, LargeBodyRef, TurnId,
};

use collaboration_contracts::SessionEventHubError;

use super::ProviderSessionEventHub;
use crate::session_saves::RetryDelay;

/// A user message the Router sent to the agent, to be placed in the session's typed view.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RouterUserMessage {
    pub item_id: ItemId,
    pub turn: TurnId,
    pub text: BoundedText,
    /// Who sent the message.
    pub sender: String,
    /// The sending screen's own row id (D44).
    pub display_alias: Option<String>,
    /// The full body, when the message is kept by reference (R78).
    pub body_ref: Option<LargeBodyRef>,
    pub first_seen_at_ms: FirstSeenAtMs,
    /// The whole text the agent was sent, which its echo repeats. Held in memory only to
    /// recognise that echo; never placed or saved, as `text` may be a cut preview (B1).
    pub echo_match_text: String,
}

/// Where the hub placed the Router's user message, the item id it is known by there and when
/// the hub first saw it. The id and first sight are the caller's, unless the agent echoed the
/// message before the Router placed it: then the echo's item, already given its id, place and
/// first sight, becomes the Router's message and keeps all three (R25, M12). The command owner
/// saves the message under exactly these.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PlacedRouterUserMessage {
    pub id: ItemId,
    pub order: ItemOrder,
    pub first_seen_at_ms: FirstSeenAtMs,
}

/// Whether the agent's echoed user text is the Router's message: the whole text the agent was
/// sent, or the start of it as a streamed echo has it so far. An empty echo says nothing.
pub(super) fn echoes(echo_match_text: &str, echo_text: &str) -> bool {
    !echo_text.is_empty() && echo_match_text.starts_with(echo_text)
}

/// One Router-placed message still waiting for the agent's echo of it.
#[derive(Clone)]
pub(super) struct AwaitedEcho {
    pub(super) turn: TurnId,
    /// The whole text the agent was sent.
    pub(super) echo_match_text: String,
    pub(super) order: u64,
}

/// The Router-placed messages whose echo has not been seen, oldest first.
#[derive(Default)]
pub(super) struct AwaitedRouterEchoes {
    awaited: VecDeque<AwaitedEcho>,
}

impl AwaitedRouterEchoes {
    pub(super) fn await_echo(&mut self, turn: TurnId, echo_match_text: String, order: u64) {
        self.awaited.push_back(AwaitedEcho {
            turn,
            echo_match_text,
            order,
        });
    }

    /// The oldest awaited message on `turn` that `echo_text` echoes, removed from the waiting
    /// list and returned so a staged batch rollback can restore it (F2).
    pub(super) fn take_echoed(&mut self, turn: &TurnId, echo_text: &str) -> Option<AwaitedEcho> {
        let position = self.awaited.iter().position(|awaited| {
            awaited.turn == *turn && echoes(&awaited.echo_match_text, echo_text)
        })?;
        self.awaited.remove(position)
    }

    /// The turn ended: removes and returns its un-echoed messages so a rollback can restore them.
    pub(super) fn forget_turn(&mut self, turn: &TurnId) -> Vec<AwaitedEcho> {
        let mut removed = Vec::new();
        let mut kept = VecDeque::with_capacity(self.awaited.len());
        while let Some(awaited) = self.awaited.pop_front() {
            if awaited.turn == *turn {
                removed.push(awaited);
            } else {
                kept.push_back(awaited);
            }
        }
        self.awaited = kept;
        removed
    }

    /// Retains awaited echoes belonging to `turn`, removing and returning all others (G3).
    pub(super) fn retain_turn(&mut self, turn: &TurnId) -> Vec<AwaitedEcho> {
        let mut removed = Vec::new();
        let mut kept = VecDeque::with_capacity(self.awaited.len());
        while let Some(awaited) = self.awaited.pop_front() {
            if awaited.turn == *turn {
                kept.push_back(awaited);
            } else {
                removed.push(awaited);
            }
        }
        self.awaited = kept;
        removed
    }

    pub(super) fn take_all(&mut self) -> Vec<AwaitedEcho> {
        self.awaited.drain(..).collect()
    }

    /// Restores removed echoes in their original allocation order (`order: u64`) across both
    /// earlier prompts and any later prompts placed while history was unlocked (G2).
    pub(super) fn restore_ordered(&mut self, echoes: Vec<AwaitedEcho>) {
        if echoes.is_empty() {
            return;
        }
        for echo in echoes {
            if !self
                .awaited
                .iter()
                .any(|existing| existing.order == echo.order)
            {
                self.awaited.push_back(echo);
            }
        }
        self.awaited
            .make_contiguous()
            .sort_by_key(|echo| echo.order);
    }
}

#[cfg(test)]
pub(crate) struct LoadedRouterHistory(std::sync::Arc<tokio::sync::Mutex<super::SessionHistory>>);

impl ProviderSessionEventHub {
    /// Places the Router's own user message at the next place of the session's typed items
    /// and returns its id and place; the command owner saves the message under both. Nothing
    /// is saved to the session log here. A failed read of the next place waits
    /// for the log to recover, leaving the session available between attempts.
    ///
    /// # Errors
    ///
    /// [`SessionEventHubError::SessionNotFound`] when the original history is gone.
    /// [`SessionEventHubError::Unavailable`] when the view refuses the item, such
    /// as an item id it has already placed.
    pub async fn place_router_user_message_live(
        &self,
        session: &SessionRef,
        message: RouterUserMessage,
    ) -> Result<PlacedRouterUserMessage, SessionEventHubError> {
        let history = self.loaded_history(session).await?;
        self.place_router_user_message_in_history(session, &history, message)
            .await
    }

    #[cfg(test)]
    pub(crate) async fn loaded_history_for_router_placement_test(
        &self,
        session: &SessionRef,
    ) -> Result<LoadedRouterHistory, SessionEventHubError> {
        self.loaded_history(session).await.map(LoadedRouterHistory)
    }

    #[cfg(test)]
    pub(crate) async fn place_router_user_message_after_visibility_test(
        &self,
        session: &SessionRef,
        history: &LoadedRouterHistory,
        message: RouterUserMessage,
    ) -> Result<PlacedRouterUserMessage, SessionEventHubError> {
        self.place_router_user_message_in_history(session, &history.0, message)
            .await
    }

    async fn place_router_user_message_in_history(
        &self,
        session: &SessionRef,
        history: &std::sync::Arc<tokio::sync::Mutex<super::SessionHistory>>,
        message: RouterUserMessage,
    ) -> Result<PlacedRouterUserMessage, SessionEventHubError> {
        let mut retry = RetryDelay::default();
        loop {
            let mut locked = history.lock().await;
            // Agent staging may have established the floor or placed an echo during the pause.
            if let Some(writer) = &self.session_log
                && locked.typed.needs_place_floor()
            {
                match writer
                    .next_item_place(&crate::session_log_key(session))
                    .await
                {
                    Ok(next_place) => locked.typed.seed_place_floor(
                        next_place.unwrap_or(switchboard_session_log::FIRST_ITEM_PLACE),
                    ),
                    Err(error) => {
                        drop(locked);
                        let pause = retry.next_pause();
                        tracing::warn!(
                            %error, ?pause,
                            "waiting to read the next item place for the Router user message"
                        );
                        self.clock.sleep_for(pause).await;
                        if !std::sync::Arc::ptr_eq(history, &self.loaded_history(session).await?) {
                            return Err(SessionEventHubError::SessionNotFound);
                        }
                        continue;
                    }
                }
            }
            return locked
                .typed
                .place_router_user_message(message)
                .map_err(|_| SessionEventHubError::Unavailable);
        }
    }
}
