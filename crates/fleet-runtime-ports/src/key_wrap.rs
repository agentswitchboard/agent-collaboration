//! AES-256-GCM wrapping of ML-DSA-65 seeds under a key-encryption key (KEK).
//!
//! The host draws every production nonce itself; a caller can never choose
//! one. The caller builds the additional authenticated data (AAD) from the
//! stored row it is sealing or opening.
use crate::ml_dsa_65::MlDsa65Seed;
use std::future::Future;
use zeroize::Zeroizing;

pub const AES_256_GCM_KEY_BYTES: usize = 32;
pub const AES_256_GCM_NONCE_BYTES: usize = 12;
pub const AES_256_GCM_TAG_BYTES: usize = 16;
/// A sealed 32-byte seed followed by its 16-byte tag.
pub const WRAPPED_SEED_CIPHERTEXT_AND_TAG_BYTES: usize = 48;

/// Raw AES-256 KEK bytes on their way into a host key handle. Zeroizes on
/// drop; no `Debug`, `Clone` or serialization.
pub struct Aes256GcmKekMaterial(Zeroizing<[u8; AES_256_GCM_KEY_BYTES]>);

impl Aes256GcmKekMaterial {
    pub fn from_secret_bytes(bytes: Zeroizing<[u8; AES_256_GCM_KEY_BYTES]>) -> Self {
        Self(bytes)
    }

    /// For host adapters importing the KEK.
    pub fn expose_secret_bytes(&self) -> &[u8; AES_256_GCM_KEY_BYTES] {
        &self.0
    }
}

/// A seed sealed under a KEK: the nonce the host drew and `ciphertext ‖ tag`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WrappedSeed {
    nonce: [u8; AES_256_GCM_NONCE_BYTES],
    ciphertext_and_tag: [u8; WRAPPED_SEED_CIPHERTEXT_AND_TAG_BYTES],
}

impl WrappedSeed {
    pub const fn from_parts(
        nonce: [u8; AES_256_GCM_NONCE_BYTES],
        ciphertext_and_tag: [u8; WRAPPED_SEED_CIPHERTEXT_AND_TAG_BYTES],
    ) -> Self {
        Self {
            nonce,
            ciphertext_and_tag,
        }
    }

    pub const fn nonce(&self) -> &[u8; AES_256_GCM_NONCE_BYTES] {
        &self.nonce
    }

    pub const fn ciphertext_and_tag(&self) -> &[u8; WRAPPED_SEED_CIPHERTEXT_AND_TAG_BYTES] {
        &self.ciphertext_and_tag
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeyWrapFailure {
    /// The tag did not authenticate the ciphertext under this KEK and AAD.
    Unauthenticated,
    /// The host CSPRNG could not produce a nonce.
    RandomnessUnavailable,
    /// The host refused to import the KEK.
    UnsupportedKey,
    Crypto,
}

/// Seals and opens seeds. Only the host draws a production nonce.
#[cfg_attr(
    not(feature = "test-support"),
    doc = "\n\nA build without `test-support` has no caller-chosen-nonce seal:\n\n```compile_fail\nuse fleet_runtime_ports::Aes256GcmKeyWrapFixedNonce;\n```"
)]
pub trait Aes256GcmKeyWrap: Clone + Send + Sync + 'static {
    /// A host-held KEK with no accessor for its bytes.
    type Kek: Send + Sync + 'static;

    fn import_kek(
        &self,
        material: Aes256GcmKekMaterial,
    ) -> impl Future<Output = Result<Self::Kek, KeyWrapFailure>> + Send;

    /// Seals `seed` under `kek` with a fresh 12-byte nonce the host draws.
    fn seal_seed(
        &self,
        kek: &Self::Kek,
        seed: &MlDsa65Seed,
        aad: &[u8],
    ) -> impl Future<Output = Result<WrappedSeed, KeyWrapFailure>> + Send;

    /// Opens `wrapped`; any tag, KEK or AAD mismatch is `Unauthenticated`.
    fn open_seed(
        &self,
        kek: &Self::Kek,
        wrapped: &WrappedSeed,
        aad: &[u8],
    ) -> impl Future<Output = Result<MlDsa65Seed, KeyWrapFailure>> + Send;
}

/// Builds the agreed envelope byte vector with a caller-chosen nonce. Tests
/// only: production builds do not compile this trait.
#[cfg(feature = "test-support")]
pub trait Aes256GcmKeyWrapFixedNonce: Aes256GcmKeyWrap {
    fn seal_seed_with_fixed_nonce(
        &self,
        kek: &Self::Kek,
        seed: &MlDsa65Seed,
        nonce: [u8; AES_256_GCM_NONCE_BYTES],
        aad: &[u8],
    ) -> impl Future<Output = Result<WrappedSeed, KeyWrapFailure>> + Send;
}
