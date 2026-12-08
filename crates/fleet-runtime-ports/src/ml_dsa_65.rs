//! ML-DSA-65 (FIPS 204) signing and verification a host supplies.
//!
//! Every call is pure FIPS 204 under the **empty context**. No call takes a
//! context, and none adds a prefix: the caller's message is signed and
//! verified exactly as given, so domain separation is the caller's
//! signed-message prefix.
use crate::{SignatureValidity, VerifyFailure};
use std::future::Future;
use zeroize::Zeroizing;

pub const ML_DSA_65_SEED_BYTES: usize = 32;
pub const ML_DSA_65_PUBLIC_KEY_BYTES: usize = 1_952;
pub const ML_DSA_65_SIGNATURE_BYTES: usize = 3_309;

/// Raw FIPS 204 ML-DSA-65 public key.
pub type MlDsa65PublicKey = [u8; ML_DSA_65_PUBLIC_KEY_BYTES];
/// Raw FIPS 204 ML-DSA-65 signature.
pub type MlDsa65Signature = [u8; ML_DSA_65_SIGNATURE_BYTES];

/// A 32-byte FIPS 204 key-generation seed. It zeroizes on drop and has no
/// `Debug`, `Clone` or serialization; the only reader is a host adapter or
/// the key-wrap port that seals it.
pub struct MlDsa65Seed(Zeroizing<[u8; ML_DSA_65_SEED_BYTES]>);

impl MlDsa65Seed {
    pub fn from_secret_bytes(bytes: Zeroizing<[u8; ML_DSA_65_SEED_BYTES]>) -> Self {
        Self(bytes)
    }

    /// For host adapters importing or sealing the seed; never for storage.
    pub fn expose_secret_bytes(&self) -> &[u8; ML_DSA_65_SEED_BYTES] {
        &self.0
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MlDsa65SigningFailure {
    /// The host CSPRNG could not produce a seed.
    RandomnessUnavailable,
    /// The host refused to import the seed as an ML-DSA-65 key.
    UnsupportedKey,
    Crypto,
}

pub trait MlDsa65Verification: Clone + Send + Sync + 'static {
    /// Verifies `signature` over exactly `message` under the empty context.
    fn verify_ml_dsa_65(
        &self,
        public_key: &MlDsa65PublicKey,
        message: &[u8],
        signature: &MlDsa65Signature,
    ) -> impl Future<Output = Result<SignatureValidity, VerifyFailure>> + Send;
}

/// A host-held signing key. It exposes only the public key derived from its
/// seed; the private key and the seed never leave the handle.
pub trait MlDsa65SigningKey: Send + Sync + 'static {
    fn public_key(&self) -> &MlDsa65PublicKey;
}

pub trait MlDsa65Signing: Clone + Send + Sync + 'static {
    type SigningKey: MlDsa65SigningKey;

    /// Draws a fresh seed from the host CSPRNG.
    fn generate_ml_dsa_65_seed(&self) -> Result<MlDsa65Seed, MlDsa65SigningFailure>;

    /// Derives the key pair from `seed` and keeps it inside the returned handle.
    fn ml_dsa_65_signing_key_from_seed(
        &self,
        seed: &MlDsa65Seed,
    ) -> impl Future<Output = Result<Self::SigningKey, MlDsa65SigningFailure>> + Send;

    /// Signs exactly `message` under the empty context.
    fn sign_ml_dsa_65(
        &self,
        key: &Self::SigningKey,
        message: &[u8],
    ) -> impl Future<Output = Result<MlDsa65Signature, MlDsa65SigningFailure>> + Send;
}
