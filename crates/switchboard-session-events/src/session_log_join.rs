//! Subscription precedes the file snapshot. A publisher can report a commit
//! the snapshot already saw, including a late reconciliation of an uncertain save.

use super::{
    OpenPartText, SessionLive, SessionLiveChange, SessionLiveCut, SessionLogHistoryId,
    SessionLogKey, SessionLogReadError, SessionLogWriter,
};
use switchboard_session_log::SessionLogHead;
use tokio::sync::broadcast::{
    Receiver,
    error::{RecvError, TryRecvError},
};

/// The history at publication matters even for unnumbered text. A replacement
/// may reuse the same item, part, revision and offset.
#[derive(Clone, Debug)]
pub struct SessionLiveEntry {
    history: SessionLogHistoryId,
    change: SessionLiveChange,
}

impl SessionLive {
    pub(super) fn send(&self, change: SessionLiveChange) {
        if let Some(history) = &self.history_id {
            let _no_readers = self.sender.send(SessionLiveEntry {
                history: history.clone(),
                change,
            });
        }
    }
}

impl SessionLiveEntry {
    pub fn change(&self) -> &SessionLiveChange {
        &self.change
    }

    pub fn history_id(&self) -> &SessionLogHistoryId {
        &self.history
    }
}

pub struct SessionLiveSubscription {
    pub history_id: Option<SessionLogHistoryId>,
    pub open_parts: Vec<OpenPartText>,
    pub changes: Receiver<SessionLiveEntry>,
}

impl SessionLogWriter {
    /// Do not bind the live history here. After restart only a save can establish it.
    pub fn subscribe_live(
        &self,
        session: &SessionLogKey,
    ) -> Result<SessionLiveSubscription, SessionLogReadError> {
        self.check_ready()?;
        let mut sessions = self.live.sessions();
        let live = sessions
            .entry(session.clone())
            .or_insert_with(SessionLive::new);
        Ok(SessionLiveSubscription {
            changes: live.sender.subscribe(),
            open_parts: live.snapshot(),
            history_id: live.history_id.clone(),
        })
    }

    /// Test fixture for observing publications after a known saved prefix.
    #[cfg(any(test, feature = "test-support"))]
    pub async fn capture_head_and_subscribe(
        &self,
        session: &SessionLogKey,
    ) -> Result<Option<SessionLiveCut>, SessionLogReadError> {
        let subscription = self.subscribe_live(session)?;
        let Some(head) = self.saved_head(session).await? else {
            return Ok(None);
        };
        Ok(Some(subscription.at_head(head)))
    }
}

impl SessionLiveSubscription {
    pub fn at_head(mut self, head: SessionLogHead) -> SessionLiveCut {
        let replaced = self.history_id.is_some_and(|old| old != head.history_id);
        if replaced {
            self.open_parts.clear();
        }
        SessionLiveCut {
            changes: SessionLiveChanges {
                history: head.history_id.clone(),
                through: head.newest_event_number,
                receiver: self.changes,
                awaiting_replacement: replaced,
            },
            history_id: head.history_id,
            durable_head: head.newest_event_number,
            last_item_place: head.last_item_place,
            open_parts: self.open_parts,
        }
    }
}

pub struct SessionLiveChanges {
    history: SessionLogHistoryId,
    through: u64,
    receiver: Receiver<SessionLiveEntry>,
    awaiting_replacement: bool,
}

impl SessionLiveChanges {
    /// Both buffered and newly received changes pass through this same boundary.
    pub fn after_head(&mut self, entry: SessionLiveEntry) -> Option<SessionLiveChange> {
        if let SessionLiveChange::HistoryReplaced { history_id } = &entry.change {
            if *history_id == self.history {
                self.awaiting_replacement = false;
                return None;
            }
            // An intermediate replacement precedes the snapshot's marker. A later
            // replacement ends this follow without changing its replay boundary.
            return (!self.awaiting_replacement).then_some(entry.change);
        }
        if self.awaiting_replacement || entry.history != self.history {
            return None;
        }
        if let SessionLiveChange::Saved(event) = &entry.change
            && (event.history_id != self.history || event.event_number <= self.through)
        {
            return None;
        }
        Some(entry.change)
    }

    pub async fn recv(&mut self) -> Result<SessionLiveChange, RecvError> {
        loop {
            let entry = self.receiver.recv().await?;
            if let Some(change) = self.after_head(entry) {
                return Ok(change);
            }
        }
    }

    pub fn try_recv(&mut self) -> Result<SessionLiveChange, TryRecvError> {
        loop {
            let entry = self.receiver.try_recv()?;
            if let Some(change) = self.after_head(entry) {
                return Ok(change);
            }
        }
    }
}
