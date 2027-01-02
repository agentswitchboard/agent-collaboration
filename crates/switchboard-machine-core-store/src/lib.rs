//! SQLite persistence for the Mac Router's outbox, inbox, and schedule run attempts.
//! Machine identity and encrypted credentials live exclusively in `credentials.sqlite`.

mod daemon_peer_generation_store;
pub use daemon_peer_generation_store::{DaemonPeerGenerationStore, GenerationError};
#[cfg(all(feature = "test-support", debug_assertions))]
mod inbox_commit_pause;
#[cfg(feature = "test-support")]
pub mod inbox_fixture;
mod inbox_store;
mod machine_local_store;
mod outbox_deadline;
mod outbox_item_state;
mod outbox_queued_write;
mod outbox_receipt_profile;
mod outbox_settlement;
mod outbox_status;
mod outbox_storage;
mod outbox_store;
mod outbox_views;
pub mod pending_session_admission_store;
mod schedule_attempt_store;
#[cfg(any(test, feature = "test-support"))]
pub mod sqlite_steps;
pub use schedule_attempt_store::{
    AcceptedAttemptRow, AcceptedTurnContext, PendingScheduleAttempt, PendingScheduleCursor,
    PendingSchedulePage, ScheduleAttemptClaim, ScheduleAttemptStore, ScheduleAttemptStoreError,
    ScheduleOutcomeWrite,
};
mod sender_outcome;
mod store_scan;
pub mod workspace_default_store;
#[cfg(all(feature = "test-support", debug_assertions))]
pub use inbox_commit_pause::HeldInboxCommit;

pub use inbox_store::{
    BOARD_NOTICE_EXPIRY_MILLIS, BoardNoticeHandoff, BoardNoticeHandoffChange,
    BoardNoticeHandoffRow, BoardNoticeSettlement, BoardNoticeTargetRow, DirectHandoff,
    DirectHandoffChange, DirectHandoffRow, HandoffCommit, HandoffReceiptRejection,
    HandoffReceiptState, InboxDecision, InboxOfferExpiry, InboxReceipt, InboxReceiptRow,
    InboxRefusalReason, InboxStore, InboxStoreError, InvalidNoticeAttemptId,
    MAX_INBOX_DELIVERY_WINDOW_MS, NotSeenReason, NoticeAttemptId, NoticeRefusalReason,
    RecordDelivery, WakeHandoff, WakeHandoffRow,
};
pub use machine_local_store::{MACHINE_LOCAL_DATABASE, MachineLocalStore, MachineLocalStoreError};
pub use outbox_queued_write::OutboxQueuedWrite;
pub use outbox_settlement::{InvalidOutboxOutcome, OutboxWriteOutcome};
pub use outbox_status::{
    LocalOutboxRefusal, OutboxAccepted, OutboxCancellation, OutboxCentralRefusal, OutboxRefusal,
    OutboxRequestKey, OutboxRequestStatus, OutboxScope,
};
pub use outbox_storage::{MachineLocalOutbox, OutboxFuture, OutboxStorage};
pub use outbox_store::{
    ClaimedBatch, MacOutbox, NewOutboxItem, OutboxInsert, OutboxStoreError, StoredOutboxWrite,
    UnansweredOutboxClaim,
};
pub use outbox_views::{
    EndedWrite, OutboxWriteTarget, OutgoingOutcome, OutgoingWrite, PendingWrite, PendingWriteState,
};
pub use sender_outcome::StoredSenderOutcome;
pub use store_scan::{RowCorruption, RowCorruptionReason, StoreScan};

pub(crate) use outbox_views::OutboxWriteContent;
