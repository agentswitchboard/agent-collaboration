//! What workspace governance (`workspace-collaboration/DEL-04`) reads and
//! plans, apart from the runtime that runs it: the caller with its live floors,
//! membership rows and events, and `workspace_join` approval rows with the
//! governance audit. Nothing here reaches the runtime, so the runtime's
//! governance methods depend on these types without a module cycle.
pub(crate) mod caller;
pub(crate) mod join_request_store;
pub(crate) mod membership_store;
pub(crate) mod session_approval_store;
pub(crate) mod workspace_access;

pub use caller::GovernanceCaller;
