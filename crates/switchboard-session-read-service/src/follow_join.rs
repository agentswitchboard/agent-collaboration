//! Subscribe before taking the durable snapshot. Keep draining during every
//! SQLite lookup, including checks of the copied live parts.
use crate::{
    follow_queue::StreamEnding, read_core::unavailable_reason, revocation_gate::RevocationGate,
};
use std::collections::VecDeque;
use switchboard_session_calls::UnavailableReason;
use switchboard_session_events::{
    SessionLiveChange, SessionLiveChanges, SessionLiveCut, SessionLiveEntry, SessionLogWriter,
};
use switchboard_session_log::SessionLogKey;
use tokio::sync::broadcast::error::RecvError;

use super::follow_filter::FollowFilter;

pub(crate) struct FollowJoin {
    pub(crate) cut: SessionLiveCut,
    pub(super) buffered: VecDeque<SessionLiveEntry>,
    pub(super) filter: FollowFilter,
}

fn buffered_bytes(entry: &SessionLiveEntry) -> usize {
    // Include identifiers on control changes too. Even empty revisions cost space.
    let bytes = match entry.change() {
        SessionLiveChange::Saved(event) => serde_json::to_vec(&(
            &event.record.payload,
            &event.record.request_id,
            event.event_id.as_str(),
            event.history_id.as_str(),
            event.event_number,
        )),
        SessionLiveChange::TextAdded(addition) => serde_json::to_vec(&(
            &addition.item_id,
            &addition.part_id,
            addition.part_revision,
            addition.from_byte,
            &addition.text,
        )),
        SessionLiveChange::PartRevision {
            item_id,
            part_id,
            part_revision,
            ..
        } => serde_json::to_vec(&(item_id, part_id, part_revision)),
        SessionLiveChange::PartClosed { item_id, part_id } => {
            serde_json::to_vec(&(item_id, part_id))
        }
        SessionLiveChange::HistoryReplaced { history_id } => {
            serde_json::to_vec(history_id.as_str())
        }
    };
    bytes.map_or(usize::MAX, |data| {
        data.len().saturating_add(entry.history_id().as_str().len())
    })
}

impl FollowJoin {
    pub(crate) async fn capture(
        writer: &SessionLogWriter,
        session: &SessionLogKey,
        max_bytes: usize,
        _gate: &RevocationGate,
    ) -> Result<Self, StreamEnding> {
        let failed = |error| StreamEnding::Unavailable(unavailable_reason(error));
        let mut subscription = writer.subscribe_live(session).map_err(failed)?;
        let mut parts = std::mem::take(&mut subscription.open_parts);
        let bound = subscription.history_id.clone();
        let mut buffered = VecDeque::new();
        let mut remaining = max_bytes;
        let snapshot = async {
            #[cfg(feature = "test-support")]
            drop(_gate.follow_join_hold().pass().await);
            let head = writer
                .saved_head(session)
                .await
                .map_err(failed)?
                .ok_or(StreamEnding::Refused)?;
            let mut filter = FollowFilter::new(head.history_id.clone(), head.newest_event_number);
            let mut visible = Vec::new();
            if bound
                .as_ref()
                .is_none_or(|history| history == &head.history_id)
            {
                for part in parts.drain(..) {
                    if filter.open(writer, &part.item_id).await? {
                        visible.push(part);
                    }
                }
            }
            Ok::<_, StreamEnding>((head, visible, filter))
        };
        tokio::pin!(snapshot);
        let (head, visible, filter) = loop {
            tokio::select! {
                result = &mut snapshot => break result?,
                next = subscription.changes.recv() => {
                    let entry = next.map_err(|error| match error {
                        RecvError::Lagged(_) => StreamEnding::CancelledOrTimedOut,
                        RecvError::Closed => StreamEnding::Unavailable(UnavailableReason::StoreUnavailable),
                    })?;
                    remaining = remaining.checked_sub(buffered_bytes(&entry)).ok_or(StreamEnding::CancelledOrTimedOut)?;
                    buffered.push_back(entry);
                }
            }
        };
        subscription.open_parts = visible;
        Ok(Self {
            cut: subscription.at_head(head),
            buffered,
            filter,
        })
    }
}

pub(super) async fn next_change(
    buffered: &mut VecDeque<SessionLiveEntry>,
    changes: &mut SessionLiveChanges,
) -> Result<SessionLiveChange, RecvError> {
    while let Some(entry) = buffered.pop_front() {
        if let Some(change) = changes.after_head(entry) {
            return Ok(change);
        }
    }
    changes.recv().await
}
