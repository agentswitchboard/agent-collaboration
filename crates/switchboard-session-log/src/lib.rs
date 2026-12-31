//! The Router's own session log (M18): one SQLite file for all sessions, written by one writer.
//!
//! Every lasting fact is a numbered event; the readable view, the search index and the draft
//! journal are kept in the same file and changed in the same forced save as the events they
//! follow. Opening an existing log applies pending migrations before serving reads.

mod approval_view;
pub mod attachment_records;
mod body_blobs;
#[cfg(test)]
mod command_cost_test;
mod command_events;
mod command_projection;
mod command_store;
mod draft_cut;
mod draft_journal;
mod event_codec;
mod pinned_reads;
#[cfg(test)]
mod position_capture_test;
mod restart_recovery;
mod schema;
mod search_index;
mod session_attachments;
mod session_log_commit;
mod session_log_error;
mod session_log_ids;
mod session_log_probe;
mod session_log_reader;
pub use session_log_reader::{OpenApprovalWaitRow, SessionLogReader};
#[cfg(test)]
mod item_agent_message_id_test;
mod session_log_store;
#[cfg(test)]
mod session_log_store_test;
#[cfg(test)]
mod session_log_test_support;
mod session_rows;
mod session_title_store;
mod store_refill;
mod waiting_list;
mod waiting_rows;
mod writer_connection;

pub use approval_view::{
    ApprovalView, ApprovalViewEntry, CentralApprovalList, CentralApprovalState, merge_approval_view,
};
pub use body_blobs::{BodyBlobInput, BodyBlobRead, BodySweepReport};
pub use command_events::{
    AdmittedPart, AdmittedPrompt, CommandEndOutcome, CommandEvent, CommandReceipt, PromptVerb,
    QueueChangeKind, QueuePauseReason, QueuedAuthority, QueuedTicket, QueuedWorkspace,
    ReceiptAction, RetiredStageEnd, WaitingEntryChange, WaitingState,
};
pub use command_store::{PlacedUnseenPrompt, StoredReceipt, WaitingPrompts};
pub use draft_journal::{
    DraftBounds, DraftRefusal, DraftRowInput, DraftSaved, DraftText, fold_draft_rows,
};
pub use event_codec::{
    EncodedSessionLogEvent, PLAIN_JSON_ENCODING, SESSION_LOG_FORMAT_VERSION, SessionLogBodyDecoder,
    SessionLogCodec, SessionLogDecodeError, SessionLogEventPayload, SessionLogEventRecord,
    TurnEndOutcome, WaitCloseState,
};
pub use pinned_reads::{CapturedPosition, HistoryStanding, ItemAsOf, ItemCut, PlaceWindow};
pub use restart_recovery::{
    RepairedTurn, SessionLogRepairReport, UnreadableLogRow, with_saved_text,
};
pub use schema::{
    BUSY_ATTEMPTS_WITHIN_A19, DraftEncoding, DraftLayout, DraftPart, ItemState, SearchSpeaker,
    SessionLogDurability, TurnState, WaitLocalState,
};
pub use search_index::{SearchHit, SearchReadScope, searchable_words};
pub use session_log_commit::{
    NewSessionLogEvent, SavedSessionLogEvent, SessionLogEventContext, SessionLogEventRefusal,
    SessionLogGroupError, SessionLogGroupMember, SessionLogMemberOutcome,
};
pub use session_log_error::{
    SessionLogFault, SessionLogStoreError, SessionLogTrouble, UnknownStoredKind,
};
pub use session_log_ids::{
    SessionLogEventId, SessionLogHistoryId, SessionLogIdMint, SessionLogKey,
};
pub use session_log_probe::SessionLogFaultPoint;
#[cfg(feature = "test-support")]
pub use session_log_probe::SessionLogProbe;
pub use session_log_store::{
    SessionLogHead, SessionLogStore, SessionLogViewRow, StoredApprovalWait, StoredSessionLogEvent,
};
pub use session_rows::{FIRST_ITEM_PLACE, SessionLogSessionInput, SessionRegistrationBinding};
pub use session_title_store::{
    SESSION_TITLE_MAX_BYTES, SkippedTitles, StoredTitle, UnpublishedTitles, validate_session_title,
};
pub use waiting_list::{MAX_WAITING_ENTRIES, WaitingEntry, WaitingList};

/// The log's file name under the Router's state folder, beside `provider_operations.sqlite`.
pub const SESSION_LOG_FILE_NAME: &str = "session-log.sqlite";
