//! Shared values for mailbox delivery over a machine link.
pub use central_link_protocol::MachineLinkCloseCode;
use fleet_identity_protocol::AttachmentGeneration;
use workspace_ids::MessageId;
use workspace_model::{ResolvedSender, Timestamp, central_mail::MessageRecord};

/// Per-receipt applying decision. Authority failure aborts its whole frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum MailReceiptSettlement {
    Applied,
    Stop(workspace_model::central_mail::ReceiptResult),
    AuthorityLapsed(MachineLinkCloseCode),
}

pub const WELCOME_PAGE_SIZE: usize = central_engine_model::DueBatchPolicy::DEFAULT.per_kind_cap;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WelcomeDeliveryCursor {
    pub created_at: Timestamp,
    pub message_id: MessageId,
}

pub struct WindowedDelivery {
    pub message: MessageRecord,
    pub expires_at: Timestamp,
    pub target_generation: Option<AttachmentGeneration>,
}

impl WindowedDelivery {
    #[must_use]
    pub fn cursor(&self) -> WelcomeDeliveryCursor {
        WelcomeDeliveryCursor {
            created_at: self.message.created_at,
            message_id: self.message.message_id.clone(),
        }
    }
}

pub enum WelcomeDeliveryPage {
    Ready(Vec<WindowedDelivery>),
    AuthorityLapsed(MachineLinkCloseCode),
}

/// The row and its current sender at one authorized push to the addressed machine.
pub struct ResolvedMailDelivery {
    pub message: Box<MessageRecord>,
    pub sender: ResolvedSender,
    pub expires_at: Timestamp,
    pub target_generation: Option<AttachmentGeneration>,
}

pub enum WindowedDeliveryDecision {
    Ready(ResolvedMailDelivery),
    Ineligible,
    RemoteWorkspaceUnavailable,
    AuthorityLapsed(MachineLinkCloseCode),
}

pub const WELCOME_MAX_SCAN_PAGES: usize = 4;
pub const WELCOME_MAX_SYNC_STEPS: usize = 2;
pub const WELCOME_ASYNC_CHUNK_STEPS: usize = 2;
pub const MAX_REMOTE_WORKSPACE_RETRY_ITEMS: usize = 12;
pub const REMOTE_WORKSPACE_RETRY_ATTEMPTS: u8 = 3;
pub const REMOTE_WORKSPACE_RETRY_BACKOFF_MS: [i64; 3] = [2_000, 10_000, 30_000];
pub const MAX_PERSISTED_MOVED_BACKLOG_CURSORS: usize = 4;

/// Raw SQLite BINARY ordering must survive malformed IDs and noncanonical timestamps.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct WelcomeRawCursor {
    #[serde(rename = "t")]
    pub created_at: String,
    #[serde(rename = "m")]
    pub message_id: String,
}

pub struct WelcomeScannedDelivery {
    pub delivery: WindowedDelivery,
    pub cursor: WelcomeRawCursor,
}

#[derive(Default)]
pub struct WelcomeScanPage {
    pub deliveries: Vec<WindowedDelivery>,
    pub next_cursor: Option<WelcomeRawCursor>,
    pub exhausted: bool,
    pub skipped_corrupt: usize,
    pub remote_unavailable_ids: Vec<MessageId>,
    /// The inner None resumes at the start when the first row overflowed.
    pub remote_unavailable_overflow_cursor: Option<Option<WelcomeRawCursor>>,
}

pub enum WelcomeScanOutcome {
    Ready(WelcomeScanPage),
    AuthorityLapsed(MachineLinkCloseCode),
}
