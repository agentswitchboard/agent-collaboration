//! HMAC-SHA512 a host supplies: full 64-byte tags and constant-time checks.
use std::future::Future;
use zeroize::Zeroizing;

pub const HMAC_SHA512_TAG_BYTES: usize = 64;

/// A full, never-truncated HMAC-SHA512 tag.
pub type HmacSha512Tag = [u8; HMAC_SHA512_TAG_BYTES];

/// Raw HMAC key bytes on their way into a host key handle. Zeroizes on drop;
/// no `Debug`, `Clone` or serialization.
pub struct HmacSha512KeyMaterial(Zeroizing<Vec<u8>>);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EmptyHmacKey;

impl HmacSha512KeyMaterial {
    pub fn from_secret_bytes(bytes: Zeroizing<Vec<u8>>) -> Result<Self, EmptyHmacKey> {
        if bytes.is_empty() {
            return Err(EmptyHmacKey);
        }
        Ok(Self(bytes))
    }

    /// For host adapters importing the key.
    pub fn expose_secret_bytes(&self) -> &[u8] {
        &self.0
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MacTagValidity {
    Valid,
    Invalid,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HmacFailure {
    UnsupportedKey,
    Crypto,
}

pub trait HmacSha512: Clone + Send + Sync + 'static {
    /// A host-held key with no accessor for its bytes.
    type Key: Send + Sync + 'static;

    fn import_hmac_sha512_key(
        &self,
        material: HmacSha512KeyMaterial,
    ) -> impl Future<Output = Result<Self::Key, HmacFailure>> + Send;

    fn compute_hmac_sha512(
        &self,
        key: &Self::Key,
        message: &[u8],
    ) -> impl Future<Output = Result<HmacSha512Tag, HmacFailure>> + Send;

    /// Compares in constant time. A tag of any length other than 64 bytes is
    /// `Invalid`, so a truncated tag never verifies.
    fn verify_hmac_sha512(
        &self,
        key: &Self::Key,
        message: &[u8],
        tag: &[u8],
    ) -> impl Future<Output = Result<MacTagValidity, HmacFailure>> + Send;
}

#[cfg(test)]
#[path = "hmac_sha512_test.rs"]
mod tests;
