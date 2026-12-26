#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CustodyError {
    #[error("invalid custody account")]
    AccountKeyRejected,
    #[error("foreign Keychain service")]
    KeychainServiceRejected,
    #[error("platform Keychain unavailable in tests")]
    TestKeychainAccessForbidden,
    #[error("secret backend unavailable")]
    KeyUnavailable,
    #[error("required key missing")]
    KeyMissing,
    #[error("invalid key material")]
    InvalidKey,
    #[error("invalid custody store identifier")]
    InvalidStoreId,
    #[error("unsafe custody file or directory")]
    UnsafeStorage,
    #[error("custody file operation failed")]
    StorageFailure,
    #[error("cryptographic operation failed")]
    Crypto,
    #[error("invalid credential context")]
    InvalidContext,
    #[error("malformed or unauthenticated envelope")]
    InvalidEnvelope,
    #[error("invalid credential text")]
    InvalidSecret,
    #[error("invalid sign-in address for handoff method")]
    InvalidAuthorizationUri,
    #[error("challenge verification failed")]
    InvalidSignature,
    #[error("ceremony expired")]
    CeremonyExpired,
    #[error("invalid timestamp")]
    InvalidTimestamp,
    #[error("pending ceremony limit reached")]
    CeremonyLimitReached,
    #[error("ceremony already pending")]
    CeremonyAlreadyActive,
    #[error("ceremony absent or consumed")]
    CeremonyNotFound,
    #[error("unsupported handoff algorithm")]
    UnsupportedAlgorithm,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeychainAccessError {
    ServiceRejected,
    Unavailable,
    TestKeychainAccessForbidden,
    AlreadyExists,
}

impl From<KeychainAccessError> for CustodyError {
    fn from(error: KeychainAccessError) -> Self {
        match error {
            KeychainAccessError::ServiceRejected => Self::KeychainServiceRejected,
            KeychainAccessError::Unavailable | KeychainAccessError::AlreadyExists => {
                Self::KeyUnavailable
            }
            KeychainAccessError::TestKeychainAccessForbidden => Self::TestKeychainAccessForbidden,
        }
    }
}
