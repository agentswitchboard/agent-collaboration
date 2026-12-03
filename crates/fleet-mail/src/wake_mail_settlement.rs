//! What a settled wake mail message reports to the composition that also owns wake
//! deliveries. The mail owner names the message and how it settled; it never reads or writes
//! a wake. The composer advances the matching delivery in the same transaction, before it
//! commits.
use crate::direct_store_port::ApplyReceipt;
use workspace_ids::MessageId;
use workspace_model::{Timestamp, central_mail::MessageRefusal};

/// How a wake mail message settled.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SettledWakeOutcome {
    /// The Router completed the session's hand-over.
    Seen { completed_at: Timestamp },
    /// The Router refused the message on the session's behalf.
    Refused(MessageRefusal),
    /// Central expired the unanswered offer after its 24-hour window.
    Expired,
}

/// One wake mail message that settled in this transaction.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WakeMailSettled {
    pub message_id: MessageId,
    pub outcome: SettledWakeOutcome,
    /// Central's applying time for the settlement.
    pub settled_at: Timestamp,
}

/// A receipt's outcome, and the wake mail message it settled, when it settled one.
pub struct AppliedReceipt {
    pub outcome: ApplyReceipt,
    pub settled_wake: Option<WakeMailSettled>,
}

impl From<ApplyReceipt> for AppliedReceipt {
    fn from(outcome: ApplyReceipt) -> Self {
        Self {
            outcome,
            settled_wake: None,
        }
    }
}
