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

pub struct SessionLiveSubscription {
    pub history_id: Option<SessionLogHistoryId>,
    pub open_parts: Vec<OpenPartText>,
    pub changes: Receiver<SessionLiveChange>,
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

    /// The command owner's turn-end watch consumes the broadcast directly.
    /// Byte-bounded follows drain it during the read in the read service.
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
    receiver: Receiver<SessionLiveChange>,
    awaiting_replacement: bool,
}

impl SessionLiveChanges {
    /// Both buffered and newly received changes pass through this same boundary.
    pub fn follows_head(&mut self, change: &SessionLiveChange) -> bool {
        if let SessionLiveChange::HistoryReplaced { history_id } = change {
            if *history_id == self.history {
                self.awaiting_replacement = false;
                return false;
            }
            // A command watcher continues across replacements. A follow ends on this change.
            self.awaiting_replacement = false;
            self.history = history_id.clone();
            self.through = 0;
            return true;
        }
        if self.awaiting_replacement {
            return false;
        }
        match change {
            SessionLiveChange::Saved(event) => {
                event.history_id == self.history && event.event_number > self.through
            }
            _ => true,
        }
    }

    pub async fn recv(&mut self) -> Result<SessionLiveChange, RecvError> {
        loop {
            let change = self.receiver.recv().await?;
            if self.follows_head(&change) {
                return Ok(change);
            }
        }
    }

    pub fn try_recv(&mut self) -> Result<SessionLiveChange, TryRecvError> {
        loop {
            let change = self.receiver.try_recv()?;
            if self.follows_head(&change) {
                return Ok(change);
            }
        }
    }
}
