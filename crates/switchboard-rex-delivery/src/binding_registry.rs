//! What the Router knows of each chat that runs in Rex. The store keeps the bindings over a
//! Router restart; why a chat is not bound and how the last try ended live only here.
use crate::{
    domain::{
        RexNudgeOutcome, RexSkipReason, RexUnavailableReason, SavedRexPane, VerifiedRexBinding,
    },
    ports::RexBindingStorePort,
};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};
use workspace_ids::SessionRef;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RexTry {
    pub at_ms: i64,
    pub outcome: RexNudgeOutcome,
}
#[derive(Clone, Debug)]
pub enum RexChatState {
    Bound(VerifiedRexBinding),
    NotBound(RexNudgeOutcome),
}
#[derive(Clone, Debug)]
pub struct RexChat {
    pub state: RexChatState,
    pub last_try: Option<RexTry>,
}

#[derive(Clone)]
pub struct RexBindingRegistry {
    saved_panes_loaded: Arc<std::sync::atomic::AtomicBool>,
    chats: Arc<Mutex<BTreeMap<SessionRef, RexChat>>>,
    store: Arc<dyn RexBindingStorePort>,
}
impl RexBindingRegistry {
    pub fn new(store: Arc<dyn RexBindingStorePort>) -> Self {
        Self {
            saved_panes_loaded: Arc::default(),
            chats: Arc::default(),
            store,
        }
    }
    fn chats(&self) -> MutexGuard<'_, BTreeMap<SessionRef, RexChat>> {
        self.chats.lock().unwrap_or_else(PoisonError::into_inner)
    }
    pub fn get(&self, session: &SessionRef) -> Option<VerifiedRexBinding> {
        match &self.chats().get(session)?.state {
            RexChatState::Bound(binding) => Some(binding.clone()),
            RexChatState::NotBound(_) => None,
        }
    }
    /// Every chat seen in Rex since the Router started, or kept from before.
    pub fn report(&self) -> Vec<(SessionRef, RexChat)> {
        self.chats()
            .iter()
            .map(|(session, chat)| (session.clone(), chat.clone()))
            .collect()
    }
    /// Takes over the stored bindings. They are only claims: each is checked in full before
    /// every line, like one made a moment ago.
    pub(crate) async fn load(&self, owner_uid: u32) -> Vec<(SessionRef, VerifiedRexBinding)> {
        let stored = match self.store.load().await {
            Ok(stored) => stored,
            Err(error) => {
                tracing::warn!(%error, "the saved Rex panes could not be read");
                return Vec::new();
            }
        };
        let mut loaded = Vec::new();
        for (session, pane) in stored {
            let id = pane.binding_id;
            if let Some(binding) = pane.into_binding(owner_uid) {
                loaded.push((session, binding));
            } else {
                tracing::warn!(session = %session.session_id, "a saved Rex pane is not readable");
                self.forget(&session, id).await;
            }
        }
        let mut chats = self.chats();
        for (session, binding) in &loaded {
            // A chat may have asked again while the store was read. Its new binding is newer.
            chats.entry(session.clone()).or_insert(RexChat {
                state: RexChatState::Bound(binding.clone()),
                last_try: None,
            });
        }
        self.saved_panes_loaded
            .store(true, std::sync::atomic::Ordering::Release);
        loaded
    }
    pub(crate) async fn ensure_loaded(&self, owner_uid: u32) -> bool {
        use std::sync::atomic::Ordering;
        if !self.saved_panes_loaded.load(Ordering::Acquire) {
            self.load(owner_uid).await;
        }
        self.saved_panes_loaded.load(Ordering::Acquire)
    }
    /// The chat takes the place of an earlier one in its pane, here and in the store.
    pub(crate) async fn bind(&self, session: SessionRef, binding: VerifiedRexBinding) {
        self.save(&session, &binding).await;
        let mut chats = self.chats();
        for chat in chats.values_mut() {
            if matches!(&chat.state, RexChatState::Bound(earlier) if earlier.target == binding.target)
            {
                chat.state = RexChatState::NotBound(RexSkipReason::OtherChatOpen.into());
            }
        }
        let last_try = chats.get(&session).and_then(|chat| chat.last_try);
        chats.insert(
            session,
            RexChat {
                state: RexChatState::Bound(binding),
                last_try,
            },
        );
    }
    async fn save(&self, session: &SessionRef, binding: &VerifiedRexBinding) {
        // A chat that cannot be saved is still reachable until the Router restarts.
        if let Err(error) = self.store.save(session, SavedRexPane::from(binding)).await {
            tracing::warn!(session = %session.session_id, %error, "a Rex pane could not be saved");
        }
    }
    /// Saves a binding again that lost its row meanwhile.
    pub(crate) async fn keep_saved(&self, session: &SessionRef, binding: &VerifiedRexBinding) {
        if matches!(self.store.is_saved(binding.binding_id).await, Ok(false)) {
            self.save(session, binding).await;
        }
    }
    /// Remembers why a chat in Rex has no pane. An earlier binding stays: it is judged by its own
    /// checks, not by a later request.
    pub(crate) fn refuse(&self, session: SessionRef, reason: RexUnavailableReason) {
        let mut chats = self.chats();
        let last_try = match chats.get(&session) {
            Some(RexChat {
                state: RexChatState::Bound(_),
                ..
            }) => return,
            Some(chat) => chat.last_try,
            None => None,
        };
        chats.insert(
            session,
            RexChat {
                state: RexChatState::NotBound(reason.into()),
                last_try,
            },
        );
    }
    /// Retires only the binding that was checked, never one that replaced it meanwhile.
    pub(crate) async fn retire(
        &self,
        session: &SessionRef,
        binding: uuid::Uuid,
        reason: RexNudgeOutcome,
    ) {
        let retired = {
            let mut chats = self.chats();
            match chats.get_mut(session) {
                Some(chat) if matches!(&chat.state, RexChatState::Bound(live) if live.binding_id == binding) =>
                {
                    chat.state = RexChatState::NotBound(reason);
                    true
                }
                _ => false,
            }
        };
        if retired {
            self.forget(session, binding).await;
        }
    }
    async fn forget(&self, session: &SessionRef, binding: uuid::Uuid) {
        if let Err(error) = self.store.remove(session, binding).await {
            tracing::warn!(session = %session.session_id, %error, "a Rex pane that is gone stays saved");
        }
    }
    /// Keeps the outcome of a try, and answers whether it differs from the one before.
    pub(crate) fn tried(&self, session: &SessionRef, attempt: RexTry) -> bool {
        self.chats().get_mut(session).is_some_and(|chat| {
            let before = chat.last_try.replace(attempt);
            before.is_none_or(|before| before.outcome != attempt.outcome)
        })
    }
}
