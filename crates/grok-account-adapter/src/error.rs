#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum GrokAdapterError {
    #[error("profile is outside the authorized scope")]
    OutsideScope,
    #[error("unsafe managed profile directory")]
    UnsafeDirectory,
    #[error("profile already locked")]
    Locked,
    #[error("provider unavailable")]
    Unavailable,
    #[error("headless usage probe unsupported by Grok CLI")]
    HeadlessUsageRefused,
    #[error("Grok CLI execution failed")]
    CliFailed,
    #[error("invalid provider quota data")]
    InvalidQuota,
    #[error("commercial lease expired")]
    LeaseExpired,
    #[error("commercial delivery rejected")]
    InvalidDelivery,
    #[error("vault unavailable")]
    VaultSeamUnavailable,
    #[error("extraction of provider tokens refused")]
    OAuthExtractionRefused,
    #[error("runtime not ready")]
    DoorNotReady,
    #[error("session or epoch is stale")]
    StaleEpoch,
    #[error("leader socket path too long")]
    SocketPathTooLong,
}
impl From<GrokAdapterError> for switchboard_account_contracts::AdapterPortError {
    fn from(_: GrokAdapterError) -> Self {
        Self::Unavailable
    }
}
