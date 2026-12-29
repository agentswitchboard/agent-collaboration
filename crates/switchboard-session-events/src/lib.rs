//! In-memory publication, inventory metadata, and replay for provider sessions, and the one
//! writer of the Router's session log.

mod durable_publication;
mod provider_session_event_hub;
mod recording_health;
mod registration_lookup;
mod retry_adopted_items;
mod save_book;
mod save_machine;
mod session_saves;
pub use save_book::SaveStatus;
pub use session_saves::{SaveWait, SessionSaves};
#[cfg(test)]
mod save_book_file_test;
#[cfg(test)]
mod save_retry_test;
mod session_log_writer;

pub use durable_publication::{
    DurablePublicationOutcome, DurablePublisher, hub_session_for_log_key, session_log_input,
    session_log_key,
};
#[cfg(any(test, feature = "test-support"))]
pub use provider_session_event_hub::HeldSessionHistory;
pub use provider_session_event_hub::owner_inbox;
pub use provider_session_event_hub::owner_inbox::{SETTINGS_SYNC_WAIT, lasting_log_facts};
pub use provider_session_event_hub::{
    HubReceiveError, ITEM_LIMIT_BYTES, LiveSessionOverlay, ObservedTurnFact,
    PlacedRouterUserMessage, ProviderSessionEventHub, RouterUserMessage,
    SessionCommandListObserver, SessionRegistrationScopeLookup, SessionTitleObserver,
    SessionTurnFactObserver, SessionUsageObserver, TypedItemChange, TypedItemsAttachment,
    TypedItemsFollowPort, TypedItemsSnapshot, item_within_limit, receive_hub_event,
};
pub use recording_health::{
    BUSY_RECOVERY_PROBE_INTERVAL, FORCE_STALL_ALLOWANCE, NewTurnAdmission, RecordingBehind,
    RecordingBehindReason, RecordingBudget, RecordingHealth,
};
pub use registration_lookup::RegistrationLookup;
pub use session_log_writer::draft_journal_writer::{
    DRAFT_SAVE_TICK, DraftJournalWriter, DraftLayoutRollout, DraftPartKey, DraftTickReport,
};
pub use session_log_writer::{
    ApprovalWaitRecord, DraftSaveFailure, LivePartKind, LiveTextAddition, LiveTextRefusal,
    OpenPartText, RecoveryReadinessGate, SessionLiveChange, SessionLiveChanges, SessionLiveCut,
    SessionLiveEntry, SessionLiveSubscription, SessionLogCommitFailure, SessionLogCommitted,
    SessionLogDurableCut, SessionLogReadError, SessionLogWriter, SessionLogWriterTask,
};
/// The refusal [`SessionLogCommitFailure::Refused`] carries.
pub use switchboard_session_log::SessionLogEventRefusal;
pub use switchboard_session_log::{RepairedTurn, SESSION_LOG_FILE_NAME, SessionLogKey};

#[cfg(test)]
mod registration_scope_test;
