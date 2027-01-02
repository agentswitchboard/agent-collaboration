//! Shared connection, turn state and work frames. The provider and live reader consume these.
pub(crate) mod catalog;
pub(crate) mod connection;
#[path = "../runtime/prompt.rs"]
pub(crate) mod prompt;
pub mod session_machines;
pub(crate) mod skills;
pub(crate) mod work_frame;
