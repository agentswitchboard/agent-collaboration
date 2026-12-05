//! Persistent Hop 1 bearer tokens for interactive sessions admitted on this Mac.
//!
//! An interactive chat (Claude Code CLI, Codex CLI, Cursor CLI, Antigravity) is not
//! launched by the Router, so no ACP stdio token file is handed to it. Instead the Host
//! keeps one private file per admitted session that survives Host restarts (its contract
//! is [`interactive_session_token_file`]), and binds its digest here. These entries carry
//! no ephemeral stdio file, so `revoke_all`, the boot sweep and `Drop` never unlink them;
//! the file's lifetime belongs to admission.
//!
//! An admitted session is marked bearer-required before its token is bound and stays
//! marked even when its token file is missing or refused, so a bearerless call naming it
//! is refused instead of falling back to the session's stored Central credential.

use std::{
    io,
    sync::{Arc, Mutex, PoisonError},
};

use collaboration_contracts::{BearerRequired, BearerlessSessionCall};
use collaboration_protocol::{SessionId, SessionRef};
use interactive_session_token_file::{InteractiveSessionTokenFiles, TokenFileError};

use super::{
    RegistryState, SessionMcpTokenRegistry, TokenEntry, generate_bearer_token, token_digest,
    unlink_if_present,
};

/// Whether admission found a usable token already on disk or wrote a new one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PersistentTokenIssue {
    /// The existing private token file was kept and its digest bound.
    Reused,
    /// No token file existed; a new one was written and bound.
    Minted,
}

/// Why a persistent token could not be bound. The token is never repeated.
#[derive(Debug, thiserror::Error)]
pub enum PersistentTokenError {
    #[error(transparent)]
    File(#[from] TokenFileError),
    #[error("the session token file holds a token already bound to another session")]
    BoundToAnotherSession,
    #[error("a session token could not be generated: {0}")]
    Generate(#[source] io::Error),
}

impl SessionMcpTokenRegistry {
    /// Marks `session` as needing a Hop 1 bearer token on every coordination and workspace
    /// call, whether or not a token is bound. Answers whether the mark is new.
    pub fn require_bearer_token(&self, session: &SessionRef) -> bool {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .bearer_required
            .insert(session.clone())
    }

    /// Removes a mark [`Self::require_bearer_token`] just added, for an admission that
    /// failed before the session held any credential.
    pub fn release_bearer_requirement(&self, session: &SessionRef) {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .bearer_required
            .remove(session);
    }

    /// Starts one bearerless call naming `session_id`, unless the session requires a bearer.
    /// The check and the count are taken under one lock with [`Self::require_bearer_token`],
    /// so once a session is marked, every bearerless call naming it is either refused or
    /// already counted.
    pub(super) fn begin_bearerless_session_call(
        &self,
        session_id: &SessionId,
    ) -> Result<BearerlessSessionCall, BearerRequired> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if requires_bearer(&state, session_id) {
            return Err(BearerRequired);
        }
        *state
            .bearerless_calls
            .entry(session_id.clone())
            .or_default() += 1;
        drop(state);
        Ok(BearerlessSessionCall::new(BearerlessCallEnd {
            state: Arc::clone(&self.state),
            ended: Arc::clone(&self.bearerless_call_ended),
            session_id: session_id.clone(),
        }))
    }

    /// Resolves once no bearerless call naming `session` is in flight. Mark the session
    /// with [`Self::require_bearer_token`] first: no new bearerless call can then start, so
    /// once this resolves none that began before the mark is still running.
    pub async fn bearerless_calls_ended(&self, session: &SessionRef) {
        loop {
            let ended = self.bearerless_call_ended.notified();
            let mut ended = std::pin::pin!(ended);
            // Registered before the count is read, so an end between the two still wakes us.
            ended.as_mut().enable();
            if !self
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .bearerless_calls
                .contains_key(&session.session_id)
            {
                return;
            }
            ended.await;
        }
    }

    /// Binds `session` to its token file, writing a fresh token first when none exists.
    /// An existing unsafe or malformed file is refused, never overwritten.
    pub fn issue_persistent_token(
        &self,
        session: SessionRef,
        files: &InteractiveSessionTokenFiles,
    ) -> Result<PersistentTokenIssue, PersistentTokenError> {
        let session_id = String::from(session.session_id.clone());
        if let Some(existing) = files.read(&session_id)? {
            self.bind_persistent_digest(session, token_digest(existing.as_str()))?;
            return Ok(PersistentTokenIssue::Reused);
        }
        let bearer_token = generate_bearer_token().map_err(PersistentTokenError::Generate)?;
        files.create(&session_id, bearer_token.as_str())?;
        self.bind_persistent_digest(session, token_digest(bearer_token.as_str()))?;
        Ok(PersistentTokenIssue::Minted)
    }

    /// Re-binds an already admitted session's token after a Host restart. Answers `false`
    /// when no token file exists; never creates or rewrites one.
    pub fn adopt_persistent_token(
        &self,
        session: SessionRef,
        files: &InteractiveSessionTokenFiles,
    ) -> Result<bool, PersistentTokenError> {
        let Some(existing) = files.read(&String::from(session.session_id.clone()))? else {
            return Ok(false);
        };
        self.bind_persistent_digest(session, token_digest(existing.as_str()))?;
        Ok(true)
    }

    /// Binds `digest` to `session`. A digest already held by any other entry is refused,
    /// never reassigned.
    fn bind_persistent_digest(
        &self,
        session: SessionRef,
        digest: [u8; 32],
    ) -> Result<(), PersistentTokenError> {
        let prior_stdio_file = {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            match state.by_digest.get(&digest) {
                Some(TokenEntry::Bound { session: bound, .. }) if *bound == session => {
                    return Ok(());
                }
                Some(_) => return Err(PersistentTokenError::BoundToAnotherSession),
                None => {}
            }
            let prior = state
                .bound_by_session
                .insert(session.clone(), digest)
                .and_then(|previous| state.by_digest.remove(&previous))
                .and_then(TokenEntry::into_stdio_token_file);
            state.by_digest.insert(
                digest,
                TokenEntry::Bound {
                    session,
                    stdio_token_file: None,
                },
            );
            prior
        };
        unlink_if_present(prior_stdio_file);
        Ok(())
    }
}

/// Whether a bearerless call naming `session_id` must be refused: the session holds a bound
/// token or is an admitted session.
pub(super) fn requires_bearer(state: &RegistryState, session_id: &SessionId) -> bool {
    state
        .bound_by_session
        .keys()
        .chain(state.bearer_required.iter())
        .any(|bound| &bound.session_id == session_id)
}

/// Ends one counted bearerless call when the MCP call holding it finishes.
struct BearerlessCallEnd {
    state: Arc<Mutex<RegistryState>>,
    ended: Arc<tokio::sync::Notify>,
    session_id: SessionId,
}

impl Drop for BearerlessCallEnd {
    fn drop(&mut self) {
        {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(count) = state.bearerless_calls.get_mut(&self.session_id) {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    state.bearerless_calls.remove(&self.session_id);
                }
            }
        }
        self.ended.notify_waiters();
    }
}

#[cfg(test)]
#[path = "session_mcp_persistent_tokens_test.rs"]
mod tests;
