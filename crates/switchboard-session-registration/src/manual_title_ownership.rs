//! Whether a person renamed a session through the Router, which outranks every title its
//! provider harness gives.
//!
//! The rename itself is durable where the Router keeps its own titles; the title producer
//! asks through [`ManualTitleOwnership`] so a provider title seen after a Router restart
//! never replaces a person's.

use collaboration_protocol::SessionRef;
use std::{future::Future, pin::Pin};

/// Why it is not known whether a person renamed a session. No provider title may be sent on
/// this answer.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum ManualTitleCheckError {
    /// The record of renames cannot be read, or is still being repaired after a restart.
    #[error("the record of session renames is unavailable")]
    Unavailable,
}

pub type ManualTitleCheck<'call> =
    Pin<Box<dyn Future<Output = Result<bool, ManualTitleCheckError>> + Send + 'call>>;

/// Reads whether a person renamed a session through the Router, across Router restarts.
pub trait ManualTitleOwnership: Send + Sync {
    /// `Ok(true)` once a person renamed `target`.
    ///
    /// # Errors
    ///
    /// The record cannot answer now; ask again later.
    fn has_manual_title<'call>(&'call self, target: &'call SessionRef) -> ManualTitleCheck<'call>;
}
