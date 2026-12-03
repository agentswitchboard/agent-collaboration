//! The inbox worker's read-only page for one admitted recipient.
//!
//! Reading never changes a message's handover: only a notice written into
//! the session counts as Seen (messages/D11).

pub use workspace_ids::AdmittedLocalSession;
use workspace_ids::MessageId;
use workspace_model::central_mail::MessageRecord;

pub enum InboxRead {
    Recent { limit: usize },
    Exact { message_id: MessageId },
}

/// The inbox worker returns these messages to one admitted recipient.
pub struct RecipientInboxPage {
    messages: Vec<MessageRecord>,
}

impl RecipientInboxPage {
    pub(crate) fn new(messages: Vec<MessageRecord>) -> Self {
        Self { messages }
    }

    pub fn messages(&self) -> &[MessageRecord] {
        &self.messages
    }

    pub fn into_messages(self) -> Vec<MessageRecord> {
        self.messages
    }
}

/// The inbox worker reports why it could not read a page.
#[derive(Debug, thiserror::Error)]
pub enum InboxReadError {
    #[error("the custody task is closed")]
    Closed,
    #[error("the inbox could not be read")]
    Inbox(#[from] crate::inbox_error::InboxCustodyError),
}
