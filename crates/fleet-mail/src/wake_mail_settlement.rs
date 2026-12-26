//! What a settled wake mail message reports to the composition that also owns wake
//! deliveries. The mail owner names the message and how it settled; it never reads or writes
//! a wake. The composer advances the matching delivery in the same transaction, before it
//! commits.
use crate::direct_store_port::SettledReceiptOutcome;
use workspace_ids::{MachineId, MessageId};
use workspace_model::{Timestamp, central_mail::MessageRefusal};

/// How a wake mail message settled.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SettledWakeOutcome {
    /// The Router took the message into its inbox; the session has not had it yet.
    Delivered,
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

/// The Router refused, on the session's behalf, a wake message it already holds. The mail owner
/// answers it as already settled and writes nothing, unless the composer knows a delivery's
/// hand-off is still in flight under that message: then the composer applies the refusal with
/// [`crate::refuse_held_wake`] in this same transaction.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HeldWakeRefusal {
    pub message_id: MessageId,
    pub target: MachineId,
    pub reason: MessageRefusal,
    pub refused_at: Timestamp,
}

/// The Router reported that its hand-over of a wake message it already holds ended without a
/// known outcome. The mail row stays `delivered` and writes nothing; the composer settles the
/// matching wake delivery in this same transaction.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HeldWakeNotKnown {
    pub message_id: MessageId,
    pub settled_at: Timestamp,
}

/// A receipt's outcome, and the wake mail message it settled, when it settled one.
pub(crate) struct AppliedReceipt {
    pub outcome: SettledReceiptOutcome,
    pub settled_wake: Option<WakeMailSettled>,
    pub held_wake_refusal: Option<HeldWakeRefusal>,
    pub held_wake_not_known: Option<HeldWakeNotKnown>,
}

impl From<SettledReceiptOutcome> for AppliedReceipt {
    fn from(outcome: SettledReceiptOutcome) -> Self {
        Self {
            outcome,
            settled_wake: None,
            held_wake_refusal: None,
            held_wake_not_known: None,
        }
    }
}
