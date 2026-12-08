//! Which provider sessions have a running title lane (`sessions/DEL-22`,
//! R57), so a lane can be retired when its registration ends.
//!
//! The registration owns this table: every path that forgets a registration
//! locally retires the session's lane, which cancels the lane's task and
//! drops its entry. A lane that ends on its own drops its entry too, so the
//! table holds only running lanes.

use collaboration_protocol::SessionRef;
use fleet_identity_protocol::SessionTitle;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

#[derive(Clone, Default)]
pub(crate) struct TitleLanes(Arc<Mutex<LaneTable>>);

struct LaneTable {
    next_lane: u64,
    lanes: HashMap<SessionRef, RunningLane>,
    /// Lane tasks that have started and not yet finished.
    #[cfg(any(test, feature = "test-support"))]
    running_tasks: watch::Sender<usize>,
}

impl Default for LaneTable {
    fn default() -> Self {
        Self {
            next_lane: 0,
            lanes: HashMap::new(),
            #[cfg(any(test, feature = "test-support"))]
            running_tasks: watch::channel(0).0,
        }
    }
}

struct RunningLane {
    id: LaneId,
    newest: watch::Sender<SessionTitle>,
    retired: CancellationToken,
}

/// Tells one lane apart from a later lane for the same session.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct LaneId(u64);

/// What a newly opened lane's task runs with.
pub(crate) struct OpenedLane {
    pub(crate) id: LaneId,
    pub(crate) titles: watch::Receiver<SessionTitle>,
    /// Cancelled when the session's registration ends or the producer stops.
    pub(crate) retired: CancellationToken,
}

impl TitleLanes {
    fn table(&self) -> MutexGuard<'_, LaneTable> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Hands `title` to the session's running lane, or opens a lane for it,
    /// returning what the new lane's task needs.
    pub(crate) fn offer(
        &self,
        target: &SessionRef,
        title: SessionTitle,
        stopped: &CancellationToken,
    ) -> Option<OpenedLane> {
        let mut table = self.table();
        if let Some(lane) = table.lanes.get(target) {
            lane.newest.send_replace(title);
            return None;
        }
        let id = LaneId(table.next_lane);
        table.next_lane = table.next_lane.wrapping_add(1);
        let (newest, titles) = watch::channel(title);
        let retired = stopped.child_token();
        table.lanes.insert(
            target.clone(),
            RunningLane {
                id,
                newest,
                retired: retired.clone(),
            },
        );
        #[cfg(any(test, feature = "test-support"))]
        table
            .running_tasks
            .send_modify(|count| *count = count.saturating_add(1));
        Some(OpenedLane {
            id,
            titles,
            retired,
        })
    }

    /// The session's registration ended: its lane stops and is forgotten.
    pub(crate) fn retire(&self, target: &SessionRef) {
        if let Some(lane) = self.table().lanes.remove(target) {
            lane.retired.cancel();
        }
    }

    /// Lane `id`'s task returned. Its entry goes, unless the lane was already
    /// retired and a newer lane for the session took its place.
    pub(crate) fn finish(&self, target: &SessionRef, id: LaneId) {
        let mut table = self.table();
        if table.lanes.get(target).is_some_and(|lane| lane.id == id) {
            table.lanes.remove(target);
        }
        #[cfg(any(test, feature = "test-support"))]
        table
            .running_tasks
            .send_modify(|count| *count = count.saturating_sub(1));
    }

    /// Whether `target` has a running lane.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn has_lane(&self, target: &SessionRef) -> bool {
        self.table().lanes.contains_key(target)
    }

    /// How many lane tasks are running.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn running_tasks(&self) -> watch::Receiver<usize> {
        self.table().running_tasks.subscribe()
    }
}

#[cfg(test)]
#[path = "session_title_lanes_test.rs"]
mod tests;
