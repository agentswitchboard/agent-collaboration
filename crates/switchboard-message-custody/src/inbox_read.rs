//! The inbox worker's page for one admitted recipient.
//!
//! Once the page has reached its caller, its messages are Seen: "inbox to
//! session sent is seen" (owner, messages/D11).

use std::collections::BTreeMap;
pub use workspace_ids::AdmittedLocalSession;
use workspace_ids::MessageId;
use workspace_model::ResolvedSender;
use workspace_model::central_mail::MessageRecord;

pub enum InboxRead {
    Recent { limit: usize },
    Exact { message_id: MessageId },
}

/// The inbox worker returns these messages to one admitted recipient.
pub struct RecipientInboxPage {
    messages: Vec<MessageRecord>,
    resolved_senders: BTreeMap<MessageId, ResolvedSender>,
}

impl RecipientInboxPage {
    pub(crate) fn new(
        messages: Vec<MessageRecord>,
        resolved_senders: BTreeMap<MessageId, ResolvedSender>,
    ) -> Self {
        Self {
            messages,
            resolved_senders,
        }
    }

    pub fn messages(&self) -> &[MessageRecord] {
        &self.messages
    }

    pub fn into_parts(self) -> (Vec<MessageRecord>, BTreeMap<MessageId, ResolvedSender>) {
        (self.messages, self.resolved_senders)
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
