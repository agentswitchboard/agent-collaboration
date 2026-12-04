//! SQLite persistence for the Mac Router's machine identity, outbox and inbox.

mod enrollment_metadata_read;
mod enrollment_row;
mod enrollment_row_store;
#[cfg(all(feature = "test-support", debug_assertions))]
mod inbox_commit_pause;
mod inbox_store;
mod machine_identity_store;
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
mod schedule_attempt_store;
pub use schedule_attempt_store::{
    PendingScheduleAttempt, PendingScheduleCursor, PendingSchedulePage, ScheduleAttemptClaim,
    ScheduleAttemptStore, ScheduleAttemptStoreError, ScheduleOutcomeWrite,
};
mod sender_outcome;
mod store_scan;
#[cfg(all(feature = "test-support", debug_assertions))]
pub use inbox_commit_pause::HeldInboxCommit;

pub use enrollment_metadata_read::{
    EnrollmentMetadataQueryError, EnrollmentMetadataReadError, MachineEnrollmentMetadataRow,
    read_machine_enrollment_row,
};
pub use enrollment_row::{
    EnrollmentRowCorruption, StoredEnrollmentEnd, StoredEnrollmentRow, StoredEnrollmentRowMetadata,
    StoredInvalidEnrollmentReason,
};
pub use enrollment_row_store::{EnrollmentRowChange, EnrollmentRowStoreError, EnrollmentRowWrite};
pub use inbox_store::{
    BoardNoticeHandoff, BoardNoticeHandoffChange, BoardNoticeHandoffRow, BoardNoticeSettlement,
    DirectHandoff, DirectHandoffChange, DirectHandoffRow, HandoffCommit, HandoffReceiptRejection,
    HandoffReceiptState, InboxDecision, InboxOfferExpiry, InboxReceipt, InboxRefusalReason,
    InboxStore, InboxStoreError, InvalidNoticeAttemptId, MAX_INBOX_DELIVERY_WINDOW_MS,
    NoticeAttemptId, NoticeRefusalReason, RecordDelivery, WakeHandoff, WakeHandoffRow,
};
pub use machine_identity_store::{MachineIdentityError, load_or_create_machine_id};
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
