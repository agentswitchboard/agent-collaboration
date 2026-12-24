//! Short synchronous reservations keep provider I/O out of both owner locks.
use crate::command_ports::SideSession;
use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use switchboard_session_log::SessionLogKey;
use switchboard_session_payloads::CommandRefusalCode as Reason;
use workspace_ids::PersonId;

type Join = tokio::sync::Mutex<()>;
type ChatKey = (SessionLogKey, PersonId);
struct Slot {
    owner: ChatKey,
    id: String,
    handle: Option<Box<dyn SideSession>>,
    _lifetime: tokio::sync::oneshot::Sender<()>,
}
#[derive(Default)]
pub(crate) struct SideChatManager {
    slots: Mutex<VecDeque<Slot>>,
    joins: Mutex<BTreeMap<(SessionLogKey, String), Weak<Join>>>,
}

impl SideChatManager {
    pub(crate) fn join(&self, parent: &SessionLogKey, request: &str) -> Arc<Join> {
        let mut joins = self.joins.lock().unwrap_or_else(PoisonError::into_inner);
        joins.retain(|_, value| value.strong_count() > 0);
        let entry = joins
            .entry((parent.clone(), request.to_owned()))
            .or_default();
        if let Some(lock) = entry.upgrade() {
            return lock;
        }
        let lock = Arc::new(Join::default());
        *entry = Arc::downgrade(&lock);
        lock
    }

    pub(crate) fn reserve(
        &self,
        owner: ChatKey,
        requested: Option<&str>,
        fresh: String,
    ) -> Result<Reservation<'_>, Reason> {
        let mut slots = self.slots.lock().unwrap_or_else(PoisonError::into_inner);
        let existing = slots.iter().position(|entry| entry.owner == owner);
        if let Some(id) = requested
            && !existing
                .and_then(|i| slots.get(i))
                .is_some_and(|slot| slot.id == id)
        {
            return Err(Reason::SideChatUnsupported);
        }
        let handle = if let Some(index) = existing {
            if slots.get(index).is_none_or(|slot| slot.handle.is_none()) {
                return Err(Reason::SideChatBusy);
            }
            slots
                .remove(index)
                .and_then(|slot| slot.handle)
                .filter(|_| requested.is_some())
        } else {
            if slots.len() >= 8 {
                let index = slots
                    .iter()
                    .position(|slot| slot.handle.is_some())
                    .ok_or(Reason::SideChatBusy)?;
                slots.remove(index);
            }
            None
        };
        let id = requested.map_or(fresh, str::to_owned);
        let (lifetime, closed) = tokio::sync::oneshot::channel();
        slots.push_back(Slot {
            _lifetime: lifetime,
            owner,
            id: id.clone(),
            handle: None,
        });
        Ok(Reservation {
            manager: self,
            closed,
            id,
            handle,
            keep: false,
        })
    }

    pub(crate) fn close_parent(&self, parent: &SessionLogKey) {
        self.slots
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|slot| &slot.owner.0 != parent);
    }

    pub(crate) fn close_all(&self) {
        self.slots
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }
}

pub(crate) struct Reservation<'a> {
    manager: &'a SideChatManager,
    pub(crate) id: String,
    pub(crate) handle: Option<Box<dyn SideSession>>,
    pub(crate) keep: bool,
    pub(crate) closed: tokio::sync::oneshot::Receiver<()>,
}
impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        let mut slots = self
            .manager
            .slots
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(index) = slots.iter().position(|slot| slot.id == self.id)
            && let Some(mut slot) = slots.remove(index)
            && self.keep
        {
            slot.handle = self.handle.take();
            slots.push_back(slot);
        }
    }
}
