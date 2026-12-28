//! The interactive chats admitted on this Mac, which an MCP call may name without a token.
//!
//! No MCP client of a chat its owner opened directly ever holds a Hop 1 token, so the
//! Router believes such a chat when it names itself on a listener for this Mac. This set is
//! the whole of that trust. It is not `bearer_required`, which is marked before the owner's
//! approval and also holds chats of an earlier enrollment: a chat gets in here only once its
//! admission is complete, and each reload of the stored credentials replaces the set.

use std::{collections::HashMap, sync::PoisonError};

use collaboration_protocol::{SessionId, SessionRef};

use super::{RegistryState, SessionMcpTokenRegistry, TokenEntry, TokenHolder};

/// Keyed by session ID: one chat is admitted under one endpoint only.
pub(super) type AdmittedChats = HashMap<SessionId, SessionRef>;

impl SessionMcpTokenRegistry {
    /// Lets MCP calls name `chat`, whose admission is complete, without a token.
    pub fn admit_interactive_chat(&self, chat: &SessionRef) {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .admitted_chats
            .insert(chat.session_id.clone(), chat.clone());
    }

    /// Makes `chats`, every one admitted under the active enrollment, the only chats that
    /// MCP calls may name without a token.
    pub fn replace_admitted_interactive_chats(&self, chats: impl IntoIterator<Item = SessionRef>) {
        let admitted_chats = chats
            .into_iter()
            .map(|chat| (chat.session_id.clone(), chat))
            .collect();
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .admitted_chats = admitted_chats;
    }
}

/// The admitted chat `session_id` names. A session the Router launched and gave a token of
/// its own is never answered: it proves itself with that token.
pub(super) fn admitted_chat(state: &RegistryState, session_id: &SessionId) -> Option<SessionRef> {
    let chat = state.admitted_chats.get(session_id)?;
    (!is_router_launched(state, session_id)).then(|| chat.clone())
}

pub(super) fn is_router_launched(state: &RegistryState, session_id: &SessionId) -> bool {
    state.by_digest.values().any(|entry| {
        matches!(
            entry,
            TokenEntry::Bound { session, holder: TokenHolder::RouterLaunched, .. }
                if session.session_id == *session_id
        )
    })
}

#[cfg(test)]
#[path = "session_mcp_admitted_chats_test.rs"]
mod tests;
