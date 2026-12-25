//! One validated delivery as seen by the receipt pump.

use crate::{DirectHandoffRow, WakeHandoffRow};
use workspace_ids::MessageId;

pub enum InboxReceiptRow {
    Direct(DirectHandoffRow),
    Wake(WakeHandoffRow),
    /// A refusal without a payload or system mail without a final receipt.
    Decision {
        message_id: MessageId,
        target_generation: Option<u64>,
        delivery_receipt_confirmed: bool,
    },
}

impl InboxReceiptRow {
    pub fn message_id(&self) -> &MessageId {
        match self {
            Self::Direct(row) => &row.message_id,
            Self::Wake(row) => &row.message_id,
            Self::Decision { message_id, .. } => message_id,
        }
    }

    /// A pending delivery may predate attachment generations.
    pub fn pending_delivery_generation(&self) -> Option<Option<u64>> {
        match self {
            Self::Direct(row) => (!row.delivery_receipt_confirmed).then_some(row.target_generation),
            Self::Wake(row) => (!row.delivery_receipt_confirmed).then_some(row.target_generation),
            Self::Decision {
                target_generation,
                delivery_receipt_confirmed,
                ..
            } => (!delivery_receipt_confirmed).then_some(*target_generation),
        }
    }
}
