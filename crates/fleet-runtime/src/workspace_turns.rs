//! One write turn per workspace (Program Design, "Two requests at once").
//!
//! Central waits on a workspace store between reading and writing, so a request that
//! decides something takes its workspace's turn, reads, writes its batch and releases.
//! The turn is an in-memory async lock: one live central object holds every turn.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};
use tokio::sync::{OwnedMutexGuard, watch};
use workspace_ids::WorkspaceId;

#[derive(Default)]
pub struct WorkspaceTurns {
    turns: Mutex<BTreeMap<WorkspaceId, Arc<TurnSlot>>>,
}

struct TurnSlot {
    lock: Arc<tokio::sync::Mutex<()>>,
    release: Arc<crate::turn_release::TurnRelease>,
    /// Requests waiting to take this turn, not counting its holder.
    waiting: watch::Sender<usize>,
}

/// Holding this value is holding the workspace's turn; dropping it releases the turn.
pub struct WorkspaceTurn {
    held: crate::turn_release::HeldTurn<OwnedMutexGuard<()>>,
}
impl WorkspaceTurn {
    pub fn before_reply(mut self, reply: &crate::ReplyTurns) -> Self {
        self.held.before_reply(reply);
        self
    }
}

/// Counts one waiter for as long as it exists, so a cancelled wait still uncounts itself.
struct WaitingMark {
    slot: Arc<TurnSlot>,
}

impl WaitingMark {
    fn enter(slot: Arc<TurnSlot>) -> Self {
        slot.waiting
            .send_modify(|waiting| *waiting = waiting.saturating_add(1));
        Self { slot }
    }
}

impl Drop for WaitingMark {
    fn drop(&mut self) {
        self.slot
            .waiting
            .send_modify(|waiting| *waiting = waiting.saturating_sub(1));
    }
}

impl WorkspaceTurns {
    fn slot(&self, workspace: &WorkspaceId) -> Arc<TurnSlot> {
        let mut turns = self.turns.lock().unwrap_or_else(PoisonError::into_inner);
        turns
            .entry(workspace.clone())
            .or_insert_with(|| {
                Arc::new(TurnSlot {
                    lock: Arc::new(tokio::sync::Mutex::new(())),
                    release: Default::default(),
                    waiting: watch::Sender::new(0),
                })
            })
            .clone()
    }

    /// Waits for the workspace's turn and holds it until the returned value drops.
    pub async fn take(&self, workspace: &WorkspaceId) -> WorkspaceTurn {
        let slot = self.slot(workspace);
        let lock = slot.lock.clone();
        let waiting = WaitingMark::enter(slot.clone());
        let held = lock.lock_owned().await;
        drop(waiting);
        WorkspaceTurn {
            held: slot.release.held(held),
        }
    }

    /// Takes the turn only if it is free now; never waits (P5 change 6: the due
    /// batch skips a workspace another request is writing).
    #[must_use]
    pub fn try_take(&self, workspace: &WorkspaceId) -> Option<WorkspaceTurn> {
        let slot = self.slot(workspace);
        slot.lock
            .clone()
            .try_lock_owned()
            .ok()
            .map(|guard| WorkspaceTurn {
                held: slot.release.held(guard),
            })
    }

    pub fn take_or_watch(&self, workspace: &WorkspaceId) -> Result<WorkspaceTurn, crate::BusyTurn> {
        let slot = self.slot(workspace);
        slot.release
            .try_take(|| slot.lock.clone().try_lock_owned().ok())
            .map(|held| WorkspaceTurn { held })
    }

    /// How many requests wait for this workspace's turn (test seam).
    #[cfg(feature = "test-support")]
    #[must_use]
    pub fn waiting(&self, workspace: &WorkspaceId) -> usize {
        *self.slot(workspace).waiting.borrow()
    }

    /// Resolves once at least `count` requests wait for this workspace's turn (test seam).
    #[cfg(feature = "test-support")]
    pub async fn until_waiting(&self, workspace: &WorkspaceId, count: usize) {
        let mut waiting = self.slot(workspace).waiting.subscribe();
        // The sender lives in the slot, which the map keeps; the wait cannot be orphaned.
        let _ = waiting.wait_for(|waiting| *waiting >= count).await;
    }
}

#[cfg(test)]
#[path = "workspace_turns_test.rs"]
mod tests;
