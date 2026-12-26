#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Wake handover claims and final receipts in the existing inbox row.

use serde::{Deserialize, Serialize};
use sqlite_storage_maintenance::TransactionStart;
use workspace_ids::{CentralSessionId, MessageId, SessionRef, WakeId};
use workspace_model::{
    PostText, Timestamp,
    central_mail::{MessageBody, MessageDelivery, MessageRefusal},
};

use super::{
    HandoffCommit, HandoffReceiptState, HandoffState, InboxStore, InboxStoreError, NoticeAttemptId,
    ReceiptConfirmation, StoredDelivery, read_delivery, update_delivery,
};
use crate::StoreScan;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum WakeHandoff {
    Waiting,
    Writing {
        attempt: NoticeAttemptId,
    },
    /// The harness may have accepted the wake before its answer was lost.
    NotKnown {
        receipt: HandoffReceiptState,
    },
    Seen {
        completed_at: Timestamp,
        receipt: HandoffReceiptState,
    },
    Refused {
        reason: MessageRefusal,
        receipt: HandoffReceiptState,
    },
}

impl WakeHandoff {
    pub(super) const fn owes_receipt(self) -> bool {
        matches!(
            self,
            Self::NotKnown {
                receipt: HandoffReceiptState::Owed,
            } | Self::Seen {
                receipt: HandoffReceiptState::Owed,
                ..
            } | Self::Refused {
                receipt: HandoffReceiptState::Owed,
                ..
            }
        )
    }
}

/// The immutable wake offer and current handoff state.
pub struct WakeHandoffRow {
    pub message_id: MessageId,
    pub wake_id: WakeId,
    pub target: SessionRef,
    pub text: PostText,
    pub delivery: MessageDelivery,
    pub generation_guard: Option<CentralSessionId>,
    pub delivery_receipt_confirmed: bool,
    pub handoff: WakeHandoff,
    pub target_generation: Option<u64>,
}

impl StoredDelivery {
    fn wake_handoff(&self) -> Option<WakeHandoff> {
        if !matches!(self.message.as_ref()?.body, MessageBody::Wake { .. }) {
            return None;
        }
        match self.state.handoff {
            HandoffState::Pending => Some(WakeHandoff::Waiting),
            HandoffState::Wake { state } => Some(state),
            HandoffState::Completed
            | HandoffState::NotRequired
            | HandoffState::Direct { .. }
            | HandoffState::BoardNotice { .. } => None,
        }
    }

    pub(super) fn into_wake_handoff(self) -> Option<WakeHandoffRow> {
        let handoff = self.wake_handoff()?;
        let message = self.message?;
        let MessageBody::Wake {
            wake_id,
            text,
            delivery,
            generation_guard,
        } = message.body
        else {
            return None;
        };
        Some(WakeHandoffRow {
            message_id: self.message_id,
            wake_id,
            target: message.target,
            text,
            delivery: delivery.unwrap_or(MessageDelivery::Auto),
            generation_guard,
            delivery_receipt_confirmed: self.state.receipt == ReceiptConfirmation::Confirmed,
            handoff,
            target_generation: self.state.target_generation,
        })
    }
}

impl InboxStore {
    /// Tests inspect the entire wake handover history here, and production must not call this reader.
    pub async fn scan_wake_handoffs(
        &mut self,
    ) -> Result<StoreScan<Vec<WakeHandoffRow>>, InboxStoreError> {
        Ok(self.all_wake_rows().await?.map_healthy(|rows| {
            rows.into_iter()
                .filter_map(StoredDelivery::into_wake_handoff)
                .collect()
        }))
    }

    pub async fn scan_unfinished_wake_handoffs(
        &mut self,
    ) -> Result<StoreScan<Vec<WakeHandoffRow>>, InboxStoreError> {
        Ok(self.unfinished_handoff_rows().await?.map_healthy(|rows| {
            rows.into_iter()
                .filter_map(StoredDelivery::into_wake_handoff)
                .collect()
        }))
    }

    /// Claim or settle exactly the wake state and stored recipient the caller observed.
    pub async fn compare_and_set_wake_handoff(
        &mut self,
        message_id: &MessageId,
        expected_target: &SessionRef,
        expected: WakeHandoff,
        next: WakeHandoff,
        now: Timestamp,
    ) -> Result<HandoffCommit, InboxStoreError> {
        let mut transaction = self.store.transaction(TransactionStart::Immediate).await?;
        let Some(mut delivery) = read_delivery(&mut transaction, message_id).await? else {
            return Ok(HandoffCommit::ChangedSinceRead);
        };
        if delivery
            .message
            .as_ref()
            .is_none_or(|message| &message.target != expected_target)
            || delivery.wake_handoff() != Some(expected)
        {
            return Ok(HandoffCommit::ChangedSinceRead);
        }
        delivery.state.handoff = if next == WakeHandoff::Waiting {
            HandoffState::Pending
        } else {
            HandoffState::Wake { state: next }
        };
        update_delivery(&mut transaction, &delivery, now.timestamp_millis()).await?;
        transaction.commit().await?;
        Ok(HandoffCommit::Committed)
    }
}
