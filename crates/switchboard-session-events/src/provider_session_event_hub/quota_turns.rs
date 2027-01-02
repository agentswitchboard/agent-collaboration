//! Match Claude's projected usage metadata to ordered, live turn boundaries.
use super::ProviderSessionEventHub;
use crate::{SessionLogKey, owner_inbox::HubPublicationFact as Fact};
use serde::Deserialize;
use session_event_model::{SessionEvent, SessionItem, SessionItemKind};
use std::{
    collections::BTreeMap,
    sync::{Mutex, OnceLock, PoisonError},
};
use switchboard_session_payloads::TurnId;

#[derive(Deserialize)]
struct Usage {
    #[serde(rename = "_meta")]
    metadata: Metadata,
}
#[derive(Deserialize)]
struct Metadata {
    #[serde(rename = "_claude/rateLimit")]
    rate_limit: Limit,
}
#[derive(Deserialize)]
struct Limit {
    status: String,
}

fn rejected(item: &SessionItem) -> bool {
    item.kind == SessionItemKind::Usage
        && item.text.as_deref().is_some_and(|text| {
            serde_json::from_str::<Usage>(text)
                .is_ok_and(|usage| usage.metadata.rate_limit.status == "rejected")
        })
}

enum LiveTurn {
    Running(TurnId),
    Rejected(TurnId),
}
type OnStall = Box<dyn Fn(SessionLogKey, TurnId) + Send + Sync>;

#[derive(Default)]
pub(super) struct QuotaTurns {
    active: Mutex<BTreeMap<SessionLogKey, LiveTurn>>,
    on_stall: OnceLock<OnStall>,
}

impl QuotaTurns {
    pub(super) fn observe(&self, key: SessionLogKey, facts: &[Fact]) {
        if !matches!(key.hub_session(), Some((_, "claude-local", _))) {
            return;
        }
        let mut active = self.active.lock().unwrap_or_else(PoisonError::into_inner);
        for fact in facts {
            match fact {
                Fact::Event(SessionEvent::TurnStarted { turn_id, .. }) => {
                    active.remove(&key);
                    if let Ok(id) = turn_id.parse() {
                        active.insert(key.clone(), LiveTurn::Running(id));
                    }
                }
                Fact::Event(SessionEvent::TurnEnded { turn_id, .. })
                | Fact::PreviousTurnEnded { turn_id, .. } => {
                    if matches!(active.get(&key),Some(LiveTurn::Running(id)|LiveTurn::Rejected(id)) if id.as_str()==turn_id)
                    {
                        active.remove(&key);
                    }
                }
                Fact::ReplayBoundary | Fact::PartialReplayBoundary | Fact::HistoryUnavailable => {
                    active.remove(&key);
                }
                Fact::Event(SessionEvent::ItemStarted { item }) if rejected(item) => {
                    if let Some(turn @ LiveTurn::Running(_)) = active.get_mut(&key) {
                        let LiveTurn::Running(id) = turn else {
                            continue;
                        };
                        let id = id.clone();
                        *turn = LiveTurn::Rejected(id.clone());
                        if let Some(notify) = self.on_stall.get() {
                            notify(key.clone(), id);
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

impl ProviderSessionEventHub {
    pub fn install_quota_listener(
        &self,
        listener: impl Fn(SessionLogKey, TurnId) + Send + Sync + 'static,
    ) -> bool {
        self.quota_turns.on_stall.set(Box::new(listener)).is_ok()
    }

    pub fn turn_stalled_on_quota(&self, key: &SessionLogKey, turn: &TurnId) -> bool {
        matches!(self.quota_turns.active.lock().unwrap_or_else(PoisonError::into_inner).get(key),Some(LiveTurn::Rejected(id)) if id==turn)
    }
}

#[cfg(test)]
#[path = "quota_turns_test.rs"]
mod tests;
