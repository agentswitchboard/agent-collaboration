//! An item can carry text if it was open at the cut or opened on this follow.
use crate::{follow_queue::StreamEnding, read_core::unavailable_reason};
use std::collections::BTreeMap;
use switchboard_session_events::{SessionLiveChange, SessionLogWriter};
use switchboard_session_log::{SessionLogEventPayload, SessionLogHistoryId};
use switchboard_session_payloads::ItemId;

pub(super) struct FollowFilter {
    history: SessionLogHistoryId,
    through: u64,
    eligible: BTreeMap<ItemId, bool>,
}

impl FollowFilter {
    pub(super) fn new(history: SessionLogHistoryId, through: u64) -> Self {
        Self {
            history,
            through,
            eligible: BTreeMap::new(),
        }
    }

    pub(super) async fn open(
        &mut self,
        writer: &SessionLogWriter,
        item: &ItemId,
    ) -> Result<bool, StreamEnding> {
        if let Some(open) = self.eligible.get(item) {
            return Ok(*open);
        }
        let open = writer
            .item_open_at(&self.history, item.as_str(), self.through)
            .await
            .map_err(|error| StreamEnding::Unavailable(unavailable_reason(error)))?;
        self.eligible.insert(item.clone(), open);
        Ok(open)
    }

    pub(super) async fn accepts(
        &mut self,
        writer: &SessionLogWriter,
        change: &SessionLiveChange,
    ) -> Result<bool, StreamEnding> {
        match change {
            SessionLiveChange::Saved(event) => {
                // SessionLiveChanges has already checked this publication against the head.
                if let SessionLogEventPayload::ItemOpened { item } = &event.record.payload {
                    self.eligible.insert(item.id.clone(), true);
                }
                Ok(true)
            }
            SessionLiveChange::TextAdded(addition) => self.open(writer, &addition.item_id).await,
            SessionLiveChange::PartRevision { item_id, .. }
            | SessionLiveChange::PartClosed { item_id, .. } => self.open(writer, item_id).await,
            SessionLiveChange::HistoryReplaced { .. } => Ok(true),
        }
    }
}
