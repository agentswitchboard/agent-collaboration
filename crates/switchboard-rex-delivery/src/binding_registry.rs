//! What the Router knows of each chat that runs in Rex. The store keeps the bindings over a
//! Router restart; why a chat is not bound and how the last try ended live only here.
use crate::{
    domain::{
        RexInteractiveHarness, RexNudgeOutcome, RexSkipReason, RexUnavailableReason, SavedRexPane,
        VerifiedRexBinding, VerifiedRexTarget,
    },
    ports::{AdmittedSessionLookupPort, RexBindingStorePort},
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::{
    collections::{BTreeMap, BTreeSet},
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

/// Evidence from an announcement that did not establish a binding.
/// Rechecks may veto a load but never authorize typing into the pane.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct UncertainPaneClaim {
    pub(crate) peer_pid: i32,
    pub(crate) admission_confirmed: bool,
    pub(crate) harness: RexInteractiveHarness,
    pub(crate) target: Option<VerifiedRexTarget>,
    pub(crate) ancestors: Option<Vec<i32>>,
    /// Can disprove a claim after exit but cannot confirm a foreground program.
    pub(crate) announced_harness: Option<(i32, i64)>,
    pub(crate) foreground: Option<(i32, i64)>,
    pub(crate) foreground_pid: Option<i32>,
}

struct Entry {
    pane: Pane,
    uncertain: Option<Arc<UncertainPaneClaim>>,
    last_try: Option<RexTry>,
}

enum Pane {
    Bound(VerifiedRexBinding),
    PresenceOnly(VerifiedRexBinding, RexUnavailableReason),
    NotBound(RexNudgeOutcome),
}

impl Pane {
    fn verified(binding: VerifiedRexBinding, refusal: Option<RexUnavailableReason>) -> Self {
        match refusal {
            Some(reason) => Self::PresenceOnly(binding, reason),
            None => Self::Bound(binding),
        }
    }

    fn binding(&self) -> Option<&VerifiedRexBinding> {
        match self {
            Self::Bound(binding) | Self::PresenceOnly(binding, _) => Some(binding),
            Self::NotBound(_) => None,
        }
    }

    fn report(&self) -> RexChatState {
        match self {
            Self::Bound(binding) => RexChatState::Bound(binding.clone()),
            Self::PresenceOnly(_, reason) => RexChatState::NotBound((*reason).into()),
            Self::NotBound(reason) => RexChatState::NotBound(*reason),
        }
    }
}

#[derive(Clone)]
pub struct RexBindingRegistry {
    saved_panes_loaded: Arc<AtomicBool>,
    has_unreadable_panes: Arc<AtomicBool>,
    unreadable_sessions: Arc<Mutex<BTreeSet<SessionRef>>>,
    chats: Arc<Mutex<BTreeMap<SessionRef, Entry>>>,
    store: Arc<dyn RexBindingStorePort>,
}
impl RexBindingRegistry {
    pub fn new(store: Arc<dyn RexBindingStorePort>) -> Self {
        Self {
            saved_panes_loaded: Arc::default(),
            has_unreadable_panes: Arc::default(),
            unreadable_sessions: Arc::default(),
            chats: Arc::default(),
            store,
        }
    }
    fn chats(&self) -> MutexGuard<'_, BTreeMap<SessionRef, Entry>> {
        self.chats.lock().unwrap_or_else(PoisonError::into_inner)
    }
    pub fn get(&self, session: &SessionRef) -> Option<VerifiedRexBinding> {
        match &self.chats().get(session)?.pane {
            Pane::Bound(binding) => Some(binding.clone()),
            Pane::NotBound(_) | Pane::PresenceOnly(..) => None,
        }
    }

    pub(crate) fn presence(&self, session: &SessionRef) -> Option<VerifiedRexBinding> {
        self.chats().get(session)?.pane.binding().cloned()
    }

    pub fn is_presence_unknown(&self, session: &SessionRef) -> bool {
        self.uncertain_claim(session).is_some()
    }

    pub(crate) fn uncertain_claim(&self, session: &SessionRef) -> Option<Arc<UncertainPaneClaim>> {
        self.chats().get(session)?.uncertain.clone()
    }

    // A late observation must not erase a newer announcement while awaiting Rex.
    pub(crate) fn update_uncertain(
        &self,
        session: &SessionRef,
        checked: &Arc<UncertainPaneClaim>,
        replacement: Option<UncertainPaneClaim>,
    ) -> bool {
        let mut chats = self.chats();
        let Some(entry) = chats.get_mut(session) else {
            return false;
        };
        if !entry
            .uncertain
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, checked))
        {
            return false;
        }
        entry.uncertain = replacement.map(Arc::new);
        true
    }

    pub(crate) fn clear_uncertain(
        &self,
        session: &SessionRef,
        checked: &Arc<UncertainPaneClaim>,
    ) -> bool {
        self.update_uncertain(session, checked, None)
    }

    fn unreadable_sessions(&self) -> MutexGuard<'_, BTreeSet<SessionRef>> {
        self.unreadable_sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub fn is_saved_pane_unreadable(&self, session: &SessionRef) -> bool {
        self.unreadable_sessions().contains(session)
    }

    fn has_any_unreadable_session(&self) -> bool {
        !self.unreadable_sessions().is_empty()
    }

    pub fn has_unreadable_panes(&self) -> bool {
        self.has_unreadable_panes.load(Ordering::Acquire)
    }

    /// Every chat seen in Rex since the Router started, or kept from before.
    pub fn report(&self) -> Vec<(SessionRef, RexChat)> {
        self.chats()
            .iter()
            .map(|(session, chat)| {
                (
                    session.clone(),
                    RexChat {
                        state: chat.pane.report(),
                        last_try: chat.last_try,
                    },
                )
            })
            .collect()
    }
    /// Takes over the stored bindings. They are only claims: each is checked in full before
    /// every line, like one made a moment ago.
    pub(crate) async fn load(
        &self,
        owner_uid: u32,
        admission: &dyn AdmittedSessionLookupPort,
        nudge_enabled: bool,
    ) -> Vec<(SessionRef, VerifiedRexBinding)> {
        let stored = match self.store.load().await {
            Ok(stored) => stored,
            Err(error) => {
                self.saved_panes_loaded.store(false, Ordering::Release);
                tracing::warn!(%error, "the saved Rex panes could not be read");
                return Vec::new();
            }
        };
        let mut loaded = Vec::new();
        let mut unreadable_sessions = BTreeSet::new();
        let mut classified = Vec::new();
        for (session, pane) in stored.panes {
            if let Some(binding) = pane.into_binding(owner_uid) {
                let refusal = match admission.session_kind(&session, binding.harness).await {
                    Ok(kind) => kind.nudge_refusal(nudge_enabled),
                    Err(_) => Some(RexUnavailableReason::AdmissionUnknown),
                };
                classified.push((session.clone(), Pane::verified(binding.clone(), refusal)));
                loaded.push((session, binding));
            } else {
                tracing::warn!(session = %session.session_id, "a saved Rex pane is not readable");
                unreadable_sessions.insert(session);
            }
        }
        let mut chats = self.chats();
        for (session, pane) in classified {
            // Preserve a newer announcement or refusal that arrived during the read.
            match chats.get_mut(&session) {
                Some(entry) if entry.pane.binding().is_none() => entry.pane = pane,
                Some(_) => {}
                None => {
                    chats.insert(
                        session,
                        Entry {
                            pane,
                            uncertain: None,
                            last_try: None,
                        },
                    );
                }
            }
        }
        *self.unreadable_sessions() = unreadable_sessions;
        self.has_unreadable_panes
            .store(stored.unreadable > 0, Ordering::Release);
        self.saved_panes_loaded.store(true, Ordering::Release);
        loaded
    }

    pub(crate) async fn ensure_loaded(
        &self,
        owner_uid: u32,
        admission: &dyn AdmittedSessionLookupPort,
        nudge_enabled: bool,
    ) -> bool {
        if !self.saved_panes_loaded.load(Ordering::Acquire)
            || self.has_unreadable_panes()
            || self.has_any_unreadable_session()
        {
            self.load(owner_uid, admission, nudge_enabled).await;
        }
        self.saved_panes_loaded.load(Ordering::Acquire)
    }

    pub(crate) async fn bind(&self, session: SessionRef, binding: VerifiedRexBinding) {
        self.record_presence(session, binding, None).await;
    }

    pub(crate) async fn record_presence(
        &self,
        session: SessionRef,
        binding: VerifiedRexBinding,
        refusal: Option<RexUnavailableReason>,
    ) {
        let retained = self
            .presence(&session)
            .is_some_and(|prior| prior.binding_id == binding.binding_id);
        if retained {
            self.keep_saved(&session, &binding).await;
        } else {
            self.save(&session, &binding).await;
        }
        let mut chats = self.chats();
        for chat in chats.values_mut() {
            if chat
                .pane
                .binding()
                .is_some_and(|earlier| earlier.target == binding.target)
            {
                chat.pane = Pane::NotBound(RexSkipReason::OtherChatOpen.into());
            }
        }
        let last_try = chats.get(&session).and_then(|chat| chat.last_try);
        let pane = Pane::verified(binding, refusal);
        chats.insert(
            session,
            Entry {
                pane,
                uncertain: None,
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
    pub(crate) fn refuse(
        &self,
        session: SessionRef,
        reason: RexUnavailableReason,
        claim: Option<UncertainPaneClaim>,
    ) {
        let mut chats = self.chats();
        let entry = chats.entry(session).or_insert_with(|| Entry {
            pane: Pane::NotBound(reason.into()),
            uncertain: None,
            last_try: None,
        });
        entry.uncertain = claim.map(Arc::new);
        if entry.pane.binding().is_none() {
            entry.pane = Pane::NotBound(reason.into());
        }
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
                Some(chat)
                    if chat
                        .pane
                        .binding()
                        .is_some_and(|live| live.binding_id == binding) =>
                {
                    chat.pane = Pane::NotBound(reason);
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
