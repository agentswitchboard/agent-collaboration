//! The Router's in-process session read service (M20): inspect, page, follow, search and
//! waiting approvals over the session log, for verified callers only.
//!
//! It implements `switchboard-session-ports`' read port directly over the session log's one
//! writer: pages read as of a pinned saved event, follows join the writer's live stream at one
//! atomic cut, search reads the log's index under the caller's scope, and every reply passes
//! one revocation barrier. It never starts or loads a session, and serves no network itself.

mod approval_history;
mod attempt_client;
mod captured_position;
mod follow_queue;
mod follow_stream;
mod gate_barrier;
mod live_text_batcher;
mod page_reader;
mod pin_table;
mod read_authorization;
mod read_connection;
mod read_core;
mod read_limits;
mod read_service;
mod read_service_ports;
mod receipt_frames;
#[cfg(feature = "test-support")]
mod release_hold;
mod revocation_gate;
mod search_reader;
#[cfg(feature = "test-support")]
pub mod test_support;
mod text_bounds;
mod waiting_prompts;

pub use attempt_client::{AttemptTicket, FollowAttemptOutcome, FollowReader, ReadAttempts};
pub use follow_stream::ReadFollow;
pub use gate_barrier::GateBarrier;
pub use read_authorization::authorize_session_for;
pub use read_connection::{AdmittedLoad, LoadAdmission, ReadConnection};
pub use read_core::ReadServiceParts;
pub use read_limits::ReadLimits;
pub use read_service::SessionReadService;
pub use read_service_ports::{
    ApprovalWaitDisclosure, BindingChange, BindingChanges, BindingLease, DirectoryLookup,
    PassingWait, ReadSessionDirectory, SessionDirectoryEntry, WaitingReasonPort,
};
#[cfg(feature = "test-support")]
pub use release_hold::{HeldReleases, ReleaseHold};
pub use revocation_gate::{
    ReleaseFence, RevocationGate, Revoked, SessionRelease, WaitingPermission,
};
/// The session log key the directory names a session's log by; its one form is the log's.
pub use switchboard_session_log::SessionLogKey;
/// The verified caller every port of the read service is asked about.
pub use switchboard_session_ports::VerifiedReadPrincipal;
