//! What a pool of managed workers tells one harness's door lifecycle.
use crate::{AccountProfileId, DoorEpoch};
use workspace_ids::SessionRef;

/// Why a door lifecycle would not place a session on a worker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SessionFenceError {
    #[error("is unavailable")]
    Unavailable,
    #[error("was replaced by a newer one")]
    StaleEpoch,
    #[error("may not take this session now")]
    Fenced,
}

/// What the managed pool changes in the lifecycle, each inside its own lock.
pub trait SessionLoadFences: Send + Sync {
    fn begin_load(
        &self,
        session: &SessionRef,
        profile_id: AccountProfileId,
        epoch: DoorEpoch,
    ) -> Result<(), SessionFenceError>;
    fn confirm_load(
        &self,
        session: &SessionRef,
        profile_id: AccountProfileId,
        epoch: DoorEpoch,
    ) -> Result<(), SessionFenceError>;
    /// The load failed: the session can only be loaded again.
    fn fail_load(&self, session: &SessionRef, profile_id: AccountProfileId, epoch: DoorEpoch);
    fn close_session(&self, session: &SessionRef);
    /// The worker's epoch dies with backoff, and every session on it needs a load.
    fn worker_exited(&self, profile_id: AccountProfileId, epoch: DoorEpoch);
    /// The pool stopped the worker itself. The same as an exit, without the backoff.
    fn worker_stopped(&self, profile_id: AccountProfileId, epoch: DoorEpoch);
    /// While an account signs in, no new session is created on it.
    fn set_signing_in(&self, profile_id: AccountProfileId, signing_in: bool);
}
