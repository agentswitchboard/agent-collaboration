#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectionState {
    Unprojected,
    Syncing,
    Projected,
    DriftDetected,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectionReport {
    pub state: ProjectionState,
    pub revision: u64,
    pub observed_digest: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ProjectionError {
    #[error("extension projection is unsupported")]
    NotSupported,
    #[error("extension projection is unavailable")]
    Unavailable,
    #[error("projected content failed verification")]
    DigestMismatch,
}
