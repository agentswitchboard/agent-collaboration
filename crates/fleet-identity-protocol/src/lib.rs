//! Runtime-free contracts carried by a logged-in machine's Fleet connection.
#![forbid(unsafe_code)]

mod identity_values;
mod machine_renewal;
#[macro_use]
mod named_wire_record;
mod remote_start;
mod session_activity;
mod session_close_reopen;
pub use session_close_reopen::*;
mod session_admission_detail;
mod session_ended_since;
mod session_lifecycle;
#[path = "sessions/session_metadata.rs"]
mod session_metadata;
mod session_reattachment;
mod session_reply_context;
mod session_start_eligibility;
pub use session_start_eligibility::*;
mod session_start_execution;
pub use session_start_execution::*;
mod session_title;
mod session_wire_values;

pub use identity_values::*;
pub use machine_renewal::*;
pub use remote_start::*;
pub use session_activity::*;
pub use session_admission_detail::SessionAdmissionDetail;
pub use session_ended_since::*;
pub use session_lifecycle::*;
pub use session_metadata::*;
pub use session_reattachment::*;
pub use session_reply_context::*;
pub use session_title::*;
pub use session_wire_values::*;

/// The batch succeeded, but the facts for this one session could not be verified.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UnreadableStanding;

pub type DisplayStanding<T> = Result<T, UnreadableStanding>;
