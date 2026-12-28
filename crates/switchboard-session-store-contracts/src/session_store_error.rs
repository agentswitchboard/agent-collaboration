#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum SessionStoreError {
    /// A storage failure can leave a write committed without its receipt.
    #[error("provider operation storage unavailable (commit outcome unknown)")]
    CommitOutcomeUnknown,
    #[error("provider operation identity is invalid")]
    InvalidIdentity,
    #[error("provider operation record is invalid")]
    InvalidRecord,
    #[error("provider operation was not found")]
    NotFound,
    #[error("provider operation state does not permit this transition")]
    TransitionConflict,
    #[error("the agent session id is already recorded on this Mac")]
    SessionIdCollision,
    #[error("the session is awaiting local settlement of its Central ending")]
    SettlementPending,
}
