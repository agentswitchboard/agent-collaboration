//! One load of a session at a time. Between the first check and the moment the session's owner
//! says that it loads, a second load would be refused as "already being loaded".

use super::ExternalProviderSupervisor;
use collaboration_protocol::SessionRef;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex as StdMutex, PoisonError, Weak},
};
use tokio::sync::{Mutex, OwnedMutexGuard};

/// Held for a whole load, with the confirmation of an account's worker.
pub type SessionLoadTurn = OwnedMutexGuard<()>;

#[derive(Default)]
pub(crate) struct SessionLoadTurns {
    sessions: StdMutex<HashMap<SessionRef, Weak<Mutex<()>>>>,
}

impl SessionLoadTurns {
    fn of(&self, target: &SessionRef) -> Arc<Mutex<()>> {
        let mut sessions = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(turn) = sessions.get(target).and_then(Weak::upgrade) {
            return turn;
        }
        sessions.retain(|_, turn| turn.strong_count() > 0);
        let turn = Arc::new(Mutex::new(()));
        sessions.insert(target.clone(), Arc::downgrade(&turn));
        turn
    }
}

impl ExternalProviderSupervisor {
    /// Waits until no other load of this session runs. For whoever only needs it loaded: a
    /// prompt, a message or a wake.
    pub async fn session_load_turn(&self, target: &SessionRef) -> SessionLoadTurn {
        self.inner.session_load_turns.of(target).lock_owned().await
    }

    /// For an explicit load or resume. It does not wait: while another load runs, it is told so.
    pub(super) fn free_session_load_turn(&self, target: &SessionRef) -> Option<SessionLoadTurn> {
        self.inner
            .session_load_turns
            .of(target)
            .try_lock_owned()
            .ok()
    }
}
