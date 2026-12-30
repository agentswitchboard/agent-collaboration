#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Durable direct handover and the recipient's session-message inbox.

use serde::{Deserialize, Serialize};
use sqlite_storage_maintenance::TransactionStart;
use std::collections::BTreeSet;
use uuid::{Uuid, Variant};
use workspace_ids::{MessageId, SessionRef};
use workspace_model::{
    Timestamp,
    central_mail::{MessageBody, MessageDelivery},
};

use super::{
    HandoffState, InboxDecision, InboxOfferFamily, InboxStore, InboxStoreError, StoredDelivery,
    WakeHandoff, read_delivery, update_delivery,
};
use super::{InboxRow, inbox_row_scan::indexed_inbox_rows};
use crate::StoreScan;

/// A single notice attempt can cover several messages for one recipient.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(try_from = "String", into = "String")]
pub struct NoticeAttemptId(Uuid);

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("notice attempt id must be a canonical UUIDv7")]
pub struct InvalidNoticeAttemptId;

impl TryFrom<Uuid> for NoticeAttemptId {
    type Error = InvalidNoticeAttemptId;

    fn try_from(uuid: Uuid) -> Result<Self, Self::Error> {
        if uuid.get_version_num() != 7 || uuid.get_variant() != Variant::RFC4122 {
            return Err(InvalidNoticeAttemptId);
        }
        Ok(Self(uuid))
    }
}

impl TryFrom<String> for NoticeAttemptId {
    type Error = InvalidNoticeAttemptId;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        let uuid = Uuid::parse_str(&value).map_err(|_| InvalidNoticeAttemptId)?;
        if uuid.hyphenated().to_string() != value {
            return Err(InvalidNoticeAttemptId);
        }
        Self::try_from(uuid)
    }
}

impl From<NoticeAttemptId> for String {
    fn from(attempt: NoticeAttemptId) -> Self {
        attempt.0.hyphenated().to_string()
    }
}

impl NoticeAttemptId {
    pub fn mint(now: Timestamp) -> Self {
        let millis = u64::try_from(now.timestamp_millis()).unwrap_or_default();
        let timestamp = uuid::Timestamp::from_unix(
            uuid::NoContext,
            millis / 1_000,
            u32::try_from(millis % 1_000).unwrap_or_default() * 1_000_000,
        );
        Self(Uuid::new_v7(timestamp))
    }

    #[must_use]
    pub const fn uuid(self) -> Uuid {
        self.0
    }
}

/// Handover is independent of the original keep or refusal receipt.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum DirectHandoff {
    Waiting,
    PendingPickup {
        attempt: NoticeAttemptId,
    },
    Writing {
        attempt: NoticeAttemptId,
    },
    NotKnown,
    /// A missing reason preserves the original delivery-window cutoff encoding.
    NotSeen {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<NotSeenReason>,
    },
    /// The harness refused the notice. Central is told with a refusal
    /// receipt, so the sender learns it before the deadline.
    NoticeRefused {
        reason: NoticeRefusalReason,
        receipt: HandoffReceiptState,
    },
    Seen {
        completed_at: Timestamp,
        receipt: HandoffReceiptState,
    },
}

/// Why a kept message no longer needs a notice.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum NotSeenReason {
    SessionClosed,
}

/// Why the recipient's harness refused a notice before taking it.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum NoticeRefusalReason {
    CannotSteer,
}

/// Central's answer to the final receipt a handover owes: Seen, or a
/// notice refusal.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum HandoffReceiptState {
    Owed,
    Recorded,
    Rejected { reason: HandoffReceiptRejection },
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum HandoffReceiptRejection {
    AlreadySettled,
    NoSuchMessage,
    NotApplicable,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DirectHandoffRow {
    pub message_id: MessageId,
    pub target: SessionRef,
    pub expires_at: Timestamp,
    pub delivery: MessageDelivery,
    pub delivery_receipt_confirmed: bool,
    pub handoff: DirectHandoff,
    pub target_generation: Option<u64>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DirectHandoffChange {
    pub message_id: MessageId,
    pub expected: DirectHandoff,
    pub next: DirectHandoff,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HandoffCommit {
    Committed,
    ChangedSinceRead,
}

impl StoredDelivery {
    fn direct_handoff(&self) -> Option<DirectHandoff> {
        if self.state.family != InboxOfferFamily::Direct {
            return None;
        }
        match self.state.handoff {
            HandoffState::Pending => Some(DirectHandoff::Waiting),
            // Completion predates the named writer-take evidence. Keep it
            // readable and suppress another notice without inventing Seen.
            HandoffState::Completed => Some(DirectHandoff::NotKnown),
            HandoffState::NotRequired
            | HandoffState::BoardNotice { .. }
            | HandoffState::Wake { .. } => None,
            HandoffState::Direct { state } => Some(state),
        }
    }

    /// The session can read a message for the 60 days it is kept, also when no
    /// notice of it reached the session in time (owner).
    fn shown_in_inbox(&self) -> bool {
        match self.direct_handoff() {
            // Its sender is told Refused and that nothing was kept, so the
            // session does not read it later either.
            Some(DirectHandoff::NoticeRefused { .. }) => false,
            Some(
                DirectHandoff::Waiting
                | DirectHandoff::Writing { .. }
                | DirectHandoff::PendingPickup { .. }
                | DirectHandoff::NotKnown
                | DirectHandoff::NotSeen { .. }
                | DirectHandoff::Seen { .. },
            )
            | None => true,
        }
    }

    pub(super) fn into_direct_handoff(self) -> Option<DirectHandoffRow> {
        let handoff = self.direct_handoff()?;
        let message = self.message?;
        let MessageBody::Direct { delivery, .. } = message.body else {
            return None;
        };
        Some(DirectHandoffRow {
            message_id: self.message_id,
            target: message.target,
            expires_at: self.expires_at?,
            delivery,
            delivery_receipt_confirmed: self.state.receipt == super::ReceiptConfirmation::Confirmed,
            handoff,
            target_generation: self.state.target_generation,
        })
    }

    fn visible_to(
        self,
        target: &SessionRef,
    ) -> Option<workspace_model::central_mail::MessageRecord> {
        let message = self.message.as_ref()?;
        if self.state.decision != InboxDecision::Accepted || &message.target != target {
            return None;
        }
        let visible = match &message.body {
            MessageBody::Direct { .. } => self.shown_in_inbox(),
            MessageBody::Wake { .. } => !matches!(
                self.state.handoff,
                HandoffState::Wake {
                    state: WakeHandoff::Refused { .. }
                }
            ),
            MessageBody::Notice { .. }
            | MessageBody::Automation { .. }
            | MessageBody::DeliveryOutcome { .. } => false,
        };
        if visible { self.message } else { None }
    }
}

impl InboxStore {
    /// Looks up one retained message by primary key using the same visibility rules as the inbox.
    pub async fn direct_inbox_message(
        &mut self,
        target: &SessionRef,
        message_id: &MessageId,
    ) -> Result<StoreScan<Option<workspace_model::central_mail::MessageRecord>>, InboxStoreError>
    {
        self.project_delivery(message_id, |row| row.visible_to(target))
            .await
    }

    /// Lists the newest direct and wake messages retained for the recipient. A
    /// refused message is hidden before the limit applies (MG-2).
    pub async fn direct_inbox_messages(
        &mut self,
        target: &SessionRef,
        limit: usize,
    ) -> Result<StoreScan<Vec<workspace_model::central_mail::MessageRecord>>, InboxStoreError> {
        // One snapshot keeps offsets stable across concurrent arrivals and retention.
        let mut transaction = self.store.transaction(TransactionStart::Deferred).await?;
        let malformed = indexed_inbox_rows!(malformed_json)
            .fetch_all(&mut *transaction)
            .await?;
        let mut corrupt_rows: Vec<_> = malformed
            .into_iter()
            .filter_map(|row| row.decode().err())
            .collect();

        let mut healthy = Vec::new();
        let chunk = limit.saturating_mul(2).clamp(32, 256);
        let chunk_size = i64::try_from(chunk).unwrap_or(256);
        let mut offset = 0_i64;
        while healthy.len() < limit {
            let rows = indexed_inbox_rows!(readable_direct_inbox, target, chunk_size, offset)
                .fetch_all(&mut *transaction)
                .await?;
            let last_chunk = rows.len() < chunk;
            let scan: StoreScan<Vec<_>> = rows.into_iter().map(InboxRow::decode).collect();
            corrupt_rows.extend(scan.corrupt_rows);
            // Corrupt candidates do not consume the limit.
            healthy.extend(
                scan.healthy
                    .into_iter()
                    .filter_map(|row| row.visible_to(target))
                    .take(limit - healthy.len()),
            );
            if last_chunk {
                break;
            }
            offset += chunk_size;
        }
        transaction.commit().await?;
        Ok(StoreScan {
            healthy,
            corrupt_rows,
        })
    }

    /// The handover rows of the direct messages among `message_ids` that are
    /// addressed to `target`, found by primary key. Each stored row comes once.
    pub async fn direct_handoffs_among(
        &mut self,
        target: &SessionRef,
        message_ids: &[MessageId],
    ) -> Result<StoreScan<Vec<DirectHandoffRow>>, InboxStoreError> {
        let ids = serde_json::to_string(message_ids)?;
        let rows = indexed_inbox_rows!(receipt_answer, ids)
            .fetch_all(self.store.connection_mut().await?)
            .await?;
        let scan: StoreScan<Vec<_>> = rows.into_iter().map(InboxRow::decode).collect();
        Ok(scan.map_healthy(|rows| {
            rows.into_iter()
                .filter_map(StoredDelivery::into_direct_handoff)
                .filter(|row| &row.target == target)
                .collect()
        }))
    }

    /// Checks the owed-receipts index for any outstanding handoff receipt. Only tests call this today.
    pub async fn has_handoff_receipt_owed(&mut self) -> Result<bool, InboxStoreError> {
        let owed = indexed_inbox_rows!(any_owed_handoff_receipts)
            .fetch_one(self.store.connection_mut().await?)
            .await?;
        Ok(owed)
    }

    /// Tests inspect the entire direct handover history here, and production must not call this reader.
    pub async fn scan_direct_handoffs(
        &mut self,
    ) -> Result<StoreScan<Vec<DirectHandoffRow>>, InboxStoreError> {
        Ok(self.scan_direct_rows().await?.map_healthy(|rows| {
            rows.into_iter()
                .filter_map(StoredDelivery::into_direct_handoff)
                .collect()
        }))
    }

    /// Close also retires waiting queue and steer rows excluded from the
    /// automatic notice pass. Never replace a writing or unknown outcome.
    pub async fn waiting_direct_handoffs_for(
        &mut self,
        target: &SessionRef,
    ) -> Result<StoreScan<Vec<DirectHandoffRow>>, InboxStoreError> {
        let rows = indexed_inbox_rows!(waiting_direct_by_recipient, target)
            .fetch_all(self.store.connection_mut().await?)
            .await?;
        let scan: StoreScan<Vec<_>> = rows.into_iter().map(InboxRow::decode).collect();
        Ok(scan.map_healthy(|rows| {
            rows.into_iter()
                .filter_map(StoredDelivery::into_direct_handoff)
                .filter(|row| &row.target == target && row.handoff == DirectHandoff::Waiting)
                .collect()
        }))
    }

    /// Selects kept direct rows that can owe an automatic notice at the next mark.
    pub async fn scan_waiting_notice_handoffs(
        &mut self,
    ) -> Result<StoreScan<Vec<DirectHandoffRow>>, InboxStoreError> {
        let rows = indexed_inbox_rows!(waiting_direct_notices)
            .fetch_all(self.store.connection_mut().await?)
            .await?;
        let scan: StoreScan<Vec<_>> = rows.into_iter().map(InboxRow::decode).collect();
        Ok(scan.map_healthy(|rows| {
            rows.into_iter()
                .filter_map(StoredDelivery::into_direct_handoff)
                .filter(|row| row.handoff == DirectHandoff::Waiting)
                .collect()
        }))
    }

    async fn scan_direct_rows(
        &mut self,
    ) -> Result<StoreScan<Vec<StoredDelivery>>, InboxStoreError> {
        let rows = select_inbox_rows!(
            "message_json",
            r#"WHERE CASE WHEN json_valid(delivery_state_json)
                    THEN json_extract(delivery_state_json, '$.family') IS NOT 'system'
                    ELSE 1 END
                 ORDER BY created_at, message_id"#,
        )
        .fetch_all(self.store.connection_mut().await?)
        .await?;
        Ok(rows.into_iter().map(InboxRow::decode).collect())
    }

    /// Compare every row before committing all changes for one recipient.
    pub async fn compare_and_set_direct_handoffs(
        &mut self,
        target: &SessionRef,
        changes: &[DirectHandoffChange],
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
            if delivery.direct_handoff() != Some(change.expected)
                || delivery
                    .message
                    .as_ref()
                    .is_none_or(|message| &message.target != target)
            {
                return Ok(HandoffCommit::ChangedSinceRead);
            }
            delivery.state.handoff = HandoffState::Direct { state: change.next };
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
#[path = "inbox_handoff_test.rs"]
mod tests;

#[cfg(test)]
#[path = "pending_pickup_test.rs"]
mod pending_pickup_tests;
