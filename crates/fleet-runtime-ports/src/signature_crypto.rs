//! Signature verification needs no object runtime, storage or socket handles.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SignatureValidity {
    Valid,
    Invalid,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VerifyFailure {
    UnsupportedKey,
    Crypto,
}
