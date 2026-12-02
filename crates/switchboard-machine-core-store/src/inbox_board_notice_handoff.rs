//! A kept board notice's durable handover to its session (notices/DEL-01, V1 Case 3).
//!
//! Central writes a board notice (`MessageBody::Notice`) into a session at that session's
//! cadence. The Mac keeps it as a system delivery and hands it to the session when the session
//! is ready, in the direct notice's single-writer order: claim every waiting notice for one
//! session, offer them as one notice, then record what the writer did. A notice the writer may
//! have taken is never offered again, so a restart never hands it twice.
//!
//! A board notice does not wait for Central's receipt confirmation: Central has no later
//! settlement that withdraws a board notice, so its receipt and its handover stay independent.
//! The handover reuses the inbox's existing checked queries; it adds no SQL.

use serde::{Deserialize, Serialize};
use sqlite_storage_maintenance::TransactionStart;
use std::collections::BTreeSet;
use workspace_ids::{MessageId, SessionRef};
use workspace_model::{
    Timestamp,
    central_mail::{MessageBody, NoticeItem},
};

use super::{
    HandoffCommit, HandoffState, InboxDecision, InboxOfferFamily, InboxStore, InboxStoreError,
    NoticeAttemptId, StoredDelivery, read_delivery, update_delivery,
};
use crate::StoreScan;

/// The stored write of a board notice, between its claim and its outcome.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(super) enum BoardNoticeWrite {
    Writing {
        attempt: NoticeAttemptId,
    },
    /// The writer may have taken the notice; it is never offered again.
    NotKnown,
}

/// Where a kept board notice is in its handover to the target session.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BoardNoticeHandoff {
    Waiting,
    Writing { attempt: NoticeAttemptId },
    NotKnown,
    Handed,
}

impl BoardNoticeHandoff {
    const fn stored(self) -> HandoffState {
        match self {
            Self::Waiting => HandoffState::Pending,
            Self::Writing { attempt } => HandoffState::BoardNotice {
                state: BoardNoticeWrite::Writing { attempt },
            },
            Self::NotKnown => HandoffState::BoardNotice {
                state: BoardNoticeWrite::NotKnown,
            },
            Self::Handed => HandoffState::Completed,
        }
    }
}

/// A kept board notice with the board changes its session is told about.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BoardNoticeHandoffRow {
    pub message_id: MessageId,
    pub target: SessionRef,
    pub items: Vec<NoticeItem>,
    pub handoff: BoardNoticeHandoff,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BoardNoticeHandoffChange {
    pub message_id: MessageId,
    pub expected: BoardNoticeHandoff,
    pub next: BoardNoticeHandoff,
}

/// A board-notice write state belongs only to an accepted system row that still holds a
/// board notice.
pub(super) fn violates_board_notice_row(state_handoff: HandoffState, body: &MessageBody) -> bool {
    matches!(state_handoff, HandoffState::BoardNotice { .. })
        && !matches!(body, MessageBody::Notice { .. })
}

impl StoredDelivery {
    /// The handover of an accepted board notice, read from its stored step.
    fn board_notice_handoff(&self) -> Option<BoardNoticeHandoff> {
        if self.state.family != InboxOfferFamily::System
            || self.state.decision != InboxDecision::Accepted
            || !matches!(
                self.message.as_ref().map(|message| &message.body),
                Some(MessageBody::Notice { .. })
            )
        {
            return None;
        }
        match self.state.handoff {
            HandoffState::Pending => Some(BoardNoticeHandoff::Waiting),
            HandoffState::Completed => Some(BoardNoticeHandoff::Handed),
            HandoffState::BoardNotice {
                state: BoardNoticeWrite::Writing { attempt },
            } => Some(BoardNoticeHandoff::Writing { attempt }),
            HandoffState::BoardNotice {
                state: BoardNoticeWrite::NotKnown,
            } => Some(BoardNoticeHandoff::NotKnown),
            HandoffState::NotRequired | HandoffState::Direct { .. } => None,
        }
    }

    fn into_board_notice_handoff(self) -> Option<BoardNoticeHandoffRow> {
        let handoff = self.board_notice_handoff()?;
        let message = self.message?;
        let MessageBody::Notice { items } = message.body else {
            return None;
        };
        Some(BoardNoticeHandoffRow {
            message_id: self.message_id,
            target: message.target,
            items,
            handoff,
        })
    }
}

impl InboxStore {
    /// Kept board notices that have not finished their handover, in arrival order. A damaged
    /// row is reported in the scan and left out; every healthy notice is still returned.
    pub async fn scan_board_notice_handoffs(
        &mut self,
    ) -> Result<StoreScan<Vec<BoardNoticeHandoffRow>>, InboxStoreError> {
        Ok(self.unfinished_handoff_rows().await?.map_healthy(|rows| {
            rows.into_iter()
                .filter_map(StoredDelivery::into_board_notice_handoff)
                .collect()
        }))
    }

    /// Commits one session's board-notice handover steps together, only if every row still
    /// holds the step it was read at and still names that session.
    pub async fn compare_and_set_board_notice_handoffs(
        &mut self,
        target: &SessionRef,
        changes: &[BoardNoticeHandoffChange],
        now: Timestamp,
    ) -> Result<HandoffCommit, InboxStoreError> {
        let mut keys = BTreeSet::new();
        for change in changes {
            if !keys.insert(&change.message_id) {
                return Err(InboxStoreError::DuplicateHandoffChange {
                    message_id: change.message_id.clone(),
                });
            }
        }
        if changes.is_empty() {
            return Ok(HandoffCommit::Committed);
        }
        let mut transaction = self.store.transaction(TransactionStart::Immediate).await?;
        let mut deliveries = Vec::with_capacity(changes.len());
        for change in changes {
            let Some(mut delivery) = read_delivery(&mut transaction, &change.message_id).await?
            else {
                return Ok(HandoffCommit::ChangedSinceRead);
            };
            if delivery.board_notice_handoff() != Some(change.expected)
                || delivery
                    .message
                    .as_ref()
                    .is_none_or(|message| &message.target != target)
            {
                return Ok(HandoffCommit::ChangedSinceRead);
            }
            delivery.state.handoff = change.next.stored();
            deliveries.push(delivery);
        }
        for delivery in deliveries {
            update_delivery(&mut transaction, &delivery, now.timestamp_millis()).await?;
        }
        transaction.commit().await?;
        Ok(HandoffCommit::Committed)
    }
}

#[cfg(test)]
#[path = "inbox_board_notice_handoff_test.rs"]
mod tests;
