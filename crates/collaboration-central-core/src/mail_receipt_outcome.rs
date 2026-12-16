//! Frame results and the progress retained across a transaction retry.
use central_link_protocol::{MachineLinkCloseCode, ReceiptResult};
use workspace_ids::MessageId;

#[derive(Debug, PartialEq, Eq)]
pub enum MailReceiptBatchSettlement {
    Settled(Vec<MailReceiptSettlementItem>),
    AuthorityLapsed(MachineLinkCloseCode),
}

#[derive(Debug, PartialEq, Eq)]
pub struct MailReceiptSettlementItem {
    pub message_id: MessageId,
    pub outcome: MailReceiptItemOutcome,
}

#[derive(Debug, PartialEq, Eq)]
pub enum MailReceiptItemOutcome {
    Applied,
    Stop(ReceiptResult),
}

impl MailReceiptItemOutcome {
    pub fn result(self) -> ReceiptResult {
        match self {
            Self::Applied => ReceiptResult::Recorded,
            Self::Stop(result) => result,
        }
    }
}

#[derive(Default)]
pub(crate) struct ReceiptProgress {
    pub(crate) applied_ids: Vec<MessageId>,
    pub(crate) batch_answer_lost: bool,
}

#[cfg(feature = "test-support")]
#[derive(Default)]
pub(crate) enum ReceiptClaimProbe {
    #[default]
    Idle,
    Armed(MessageId),
    Observed(bool),
}
