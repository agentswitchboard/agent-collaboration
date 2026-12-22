//! aws-lc-rs mechanics for the runtime crypto ports; Central owns what is
//! signed, sealed and authenticated.
//!
//! Every nonce and seed comes from `SystemRandom`. HMAC verification is
//! aws-lc-rs `hmac::verify`, which compares in constant time.

use aws_lc_rs::{
    aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey},
    hmac,
    rand::{SecureRandom, SystemRandom},
    signature::{KeyPair, ML_DSA_65, ML_DSA_65_SIGNING, PqdsaKeyPair, UnparsedPublicKey},
};
use fleet_runtime_ports::{
    AES_256_GCM_NONCE_BYTES, Aes256GcmKekMaterial, Aes256GcmKeyWrap, HMAC_SHA512_TAG_BYTES,
    HmacFailure, HmacSha512, HmacSha512KeyMaterial, HmacSha512Tag, KeyWrapFailure,
    ML_DSA_65_SEED_BYTES, ML_DSA_65_SIGNATURE_BYTES, MacTagValidity, MlDsa65PublicKey, MlDsa65Seed,
    MlDsa65Signature, MlDsa65Signing, MlDsa65SigningFailure, MlDsa65SigningKey,
    MlDsa65Verification, SignatureValidity, VerifyFailure, WRAPPED_SEED_CIPHERTEXT_AND_TAG_BYTES,
    WrappedSeed,
};
use zeroize::Zeroizing;

/// ML-DSA-65 signing and verification on aws-lc-rs.
#[derive(Clone, Default)]
pub struct NativeMlDsa65;

/// The aws-lc-rs key pair stays inside; only its public key is readable.
pub struct NativeMlDsa65SigningKey {
    key_pair: PqdsaKeyPair,
    public_key: Box<MlDsa65PublicKey>,
}

impl MlDsa65SigningKey for NativeMlDsa65SigningKey {
    fn public_key(&self) -> &MlDsa65PublicKey {
        &self.public_key
    }
}

impl MlDsa65Verification for NativeMlDsa65 {
    async fn verify_ml_dsa_65(
        &self,
        public_key: &MlDsa65PublicKey,
        message: &[u8],
        signature: &MlDsa65Signature,
    ) -> Result<SignatureValidity, VerifyFailure> {
        Ok(
            if UnparsedPublicKey::new(&ML_DSA_65, public_key)
                .verify(message, signature)
                .is_ok()
            {
                SignatureValidity::Valid
            } else {
                SignatureValidity::Invalid
            },
        )
    }
}

impl MlDsa65Signing for NativeMlDsa65 {
    type SigningKey = NativeMlDsa65SigningKey;

    fn generate_ml_dsa_65_seed(&self) -> Result<MlDsa65Seed, MlDsa65SigningFailure> {
        let mut seed = Zeroizing::new([0_u8; ML_DSA_65_SEED_BYTES]);
        SystemRandom::new()
            .fill(seed.as_mut())
            .map_err(|_| MlDsa65SigningFailure::RandomnessUnavailable)?;
        Ok(MlDsa65Seed::from_secret_bytes(seed))
    }

    async fn ml_dsa_65_signing_key_from_seed(
        &self,
        seed: &MlDsa65Seed,
    ) -> Result<NativeMlDsa65SigningKey, MlDsa65SigningFailure> {
        let key_pair = PqdsaKeyPair::from_seed(&ML_DSA_65_SIGNING, seed.expose_secret_bytes())
            .map_err(|_| MlDsa65SigningFailure::UnsupportedKey)?;
        let public_key = Box::new(
            MlDsa65PublicKey::try_from(key_pair.public_key().as_ref())
                .map_err(|_| MlDsa65SigningFailure::Crypto)?,
        );
        Ok(NativeMlDsa65SigningKey {
            key_pair,
            public_key,
        })
    }

    async fn sign_ml_dsa_65(
        &self,
        key: &NativeMlDsa65SigningKey,
        message: &[u8],
    ) -> Result<MlDsa65Signature, MlDsa65SigningFailure> {
        let mut signature = [0_u8; ML_DSA_65_SIGNATURE_BYTES];
        let written = key
            .key_pair
            .sign(message, &mut signature)
            .map_err(|_| MlDsa65SigningFailure::Crypto)?;
        if written != ML_DSA_65_SIGNATURE_BYTES {
            return Err(MlDsa65SigningFailure::Crypto);
        }
        Ok(signature)
    }
}

/// AES-256-GCM seed wrapping on aws-lc-rs.
#[derive(Clone, Default)]
pub struct NativeSeedKeyWrap;

/// An aws-lc-rs AES-256-GCM key; the raw KEK bytes are not kept.
pub struct NativeKek(LessSafeKey);

impl NativeSeedKeyWrap {
    fn seal_with_nonce(
        kek: &NativeKek,
        seed: &MlDsa65Seed,
        nonce: [u8; AES_256_GCM_NONCE_BYTES],
        aad: &[u8],
    ) -> Result<WrappedSeed, KeyWrapFailure> {
        let mut in_out = Zeroizing::new(seed.expose_secret_bytes().to_vec());
        kek.0
            .seal_in_place_append_tag(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(aad),
                &mut *in_out,
            )
            .map_err(|_| KeyWrapFailure::Crypto)?;
        let sealed = <[u8; WRAPPED_SEED_CIPHERTEXT_AND_TAG_BYTES]>::try_from(in_out.as_slice())
            .map_err(|_| KeyWrapFailure::Crypto)?;
        Ok(WrappedSeed::from_parts(nonce, sealed))
    }
}

impl Aes256GcmKeyWrap for NativeSeedKeyWrap {
    type Kek = NativeKek;

    async fn import_kek(
        &self,
        material: Aes256GcmKekMaterial,
    ) -> Result<NativeKek, KeyWrapFailure> {
        let unbound = UnboundKey::new(&AES_256_GCM, material.expose_secret_bytes())
            .map_err(|_| KeyWrapFailure::UnsupportedKey)?;
        Ok(NativeKek(LessSafeKey::new(unbound)))
    }

    async fn seal_seed(
        &self,
        kek: &NativeKek,
        seed: &MlDsa65Seed,
        aad: &[u8],
    ) -> Result<WrappedSeed, KeyWrapFailure> {
        let mut nonce = [0_u8; AES_256_GCM_NONCE_BYTES];
        SystemRandom::new()
            .fill(&mut nonce)
            .map_err(|_| KeyWrapFailure::RandomnessUnavailable)?;
        Self::seal_with_nonce(kek, seed, nonce, aad)
    }

    async fn open_seed(
        &self,
        kek: &NativeKek,
        wrapped: &WrappedSeed,
        aad: &[u8],
    ) -> Result<MlDsa65Seed, KeyWrapFailure> {
        let mut in_out = Zeroizing::new(wrapped.ciphertext_and_tag().to_vec());
        let plaintext = kek
            .0
            .open_in_place(
                Nonce::assume_unique_for_key(*wrapped.nonce()),
                Aad::from(aad),
                &mut in_out,
            )
            .map_err(|_| KeyWrapFailure::Unauthenticated)?;
        if plaintext.len() != ML_DSA_65_SEED_BYTES {
            return Err(KeyWrapFailure::Crypto);
        }
        let mut seed = Zeroizing::new([0_u8; ML_DSA_65_SEED_BYTES]);
        seed.copy_from_slice(plaintext);
        Ok(MlDsa65Seed::from_secret_bytes(seed))
    }
}

#[cfg(feature = "test-support")]
impl fleet_runtime_ports::Aes256GcmKeyWrapFixedNonce for NativeSeedKeyWrap {
    async fn seal_seed_with_fixed_nonce(
        &self,
        kek: &NativeKek,
        seed: &MlDsa65Seed,
        nonce: [u8; AES_256_GCM_NONCE_BYTES],
        aad: &[u8],
    ) -> Result<WrappedSeed, KeyWrapFailure> {
        Self::seal_with_nonce(kek, seed, nonce, aad)
    }
}

/// Test-only helper deriving the FIPS 204 4,032-byte expanded ML-DSA-65 private
/// key from a synthetic `PqdsaKeyPair` (never from a product signing handle),
/// so V5 storage scanners on both Tokio and workerd scan for all three secret
/// forms (raw seed, expanded private key, seed-form PKCS#8).
#[cfg(feature = "test-support")]
pub fn synthetic_expanded_ml_dsa_65_private_key(
    seed: &[u8; ML_DSA_65_SEED_BYTES],
) -> Result<Vec<u8>, MlDsa65SigningFailure> {
    use aws_lc_rs::encoding::AsRawBytes as _;
    let pair = PqdsaKeyPair::from_seed(&ML_DSA_65_SIGNING, seed)
        .map_err(|_| MlDsa65SigningFailure::UnsupportedKey)?;
    pair.private_key()
        .as_raw_bytes()
        .map(|raw| raw.as_ref().to_vec())
        .map_err(|_| MlDsa65SigningFailure::Crypto)
}

/// HMAC-SHA512 on aws-lc-rs.
#[derive(Clone, Default)]
pub struct NativeHmacSha512;

/// An aws-lc-rs HMAC key; the raw key bytes are not kept.
pub struct NativeHmacSha512Key(hmac::Key);

impl HmacSha512 for NativeHmacSha512 {
    type Key = NativeHmacSha512Key;

    async fn import_hmac_sha512_key(
        &self,
        material: HmacSha512KeyMaterial,
    ) -> Result<NativeHmacSha512Key, HmacFailure> {
        Ok(NativeHmacSha512Key(hmac::Key::new(
            hmac::HMAC_SHA512,
            material.expose_secret_bytes(),
        )))
    }

    async fn compute_hmac_sha512(
        &self,
        key: &NativeHmacSha512Key,
        message: &[u8],
    ) -> Result<HmacSha512Tag, HmacFailure> {
        HmacSha512Tag::try_from(hmac::sign(&key.0, message).as_ref())
            .map_err(|_| HmacFailure::Crypto)
    }

    async fn verify_hmac_sha512(
        &self,
        key: &NativeHmacSha512Key,
        message: &[u8],
        tag: &[u8],
    ) -> Result<MacTagValidity, HmacFailure> {
        if tag.len() != HMAC_SHA512_TAG_BYTES {
            return Ok(MacTagValidity::Invalid);
        }
        Ok(match hmac::verify(&key.0, message, tag) {
            Ok(()) => MacTagValidity::Valid,
            Err(_) => MacTagValidity::Invalid,
        })
    }
}

#[cfg(test)]
#[path = "runtime_crypto_test.rs"]
mod tests;
