//! WebCrypto mechanics for the runtime crypto ports (needs the
//! `webcrypto_modern_algorithms` compatibility flag); Central owns what is
//! signed, sealed and authenticated.
//!
//! A seed is imported as a **non-extractable** `raw-seed` key, its public key
//! comes from `crypto.subtle.getPublicKey`, and that same key signs. Every
//! seed and nonce comes from `crypto.getRandomValues`. HMAC verification is
//! `crypto.subtle.verify`. JS copies of secret bytes are zero-filled once the
//! key is imported.

use fleet_runtime_ports::{
    AES_256_GCM_NONCE_BYTES, AES_256_GCM_TAG_BYTES, Aes256GcmKekMaterial, Aes256GcmKeyWrap,
    HMAC_SHA512_TAG_BYTES, HmacFailure, HmacSha512, HmacSha512KeyMaterial, HmacSha512Tag,
    KeyWrapFailure, ML_DSA_65_PUBLIC_KEY_BYTES, ML_DSA_65_SEED_BYTES, ML_DSA_65_SIGNATURE_BYTES,
    MacTagValidity, MlDsa65PublicKey, MlDsa65Seed, MlDsa65Signature, MlDsa65Signing,
    MlDsa65SigningFailure, MlDsa65SigningKey, MlDsa65Verification, SignatureValidity,
    VerifyFailure, WRAPPED_SEED_CIPHERTEXT_AND_TAG_BYTES, WrappedSeed,
};
use js_sys::{Array, Function, Object, Reflect, Uint8Array, futures::JsFuture};
use std::future::Future;
use worker::{
    send::{SendFuture, SendWrapper},
    wasm_bindgen::{JsCast, JsValue},
};
use zeroize::Zeroizing;

const ML_DSA_65: &str = "ML-DSA-65";
const AES_GCM_TAG_BITS: u32 = 128;

fn crypto() -> Result<web_sys::Crypto, JsValue> {
    let global: web_sys::WorkerGlobalScope = js_sys::global().unchecked_into();
    global.crypto()
}

fn subtle() -> Result<web_sys::SubtleCrypto, JsValue> {
    Ok(crypto()?.subtle())
}

/// `{ name, ...members }` for a WebCrypto algorithm parameter.
fn algorithm(name: &str, members: &[(&str, JsValue)]) -> Result<Object, JsValue> {
    let object = Object::new();
    Reflect::set(&object, &"name".into(), &name.into())?;
    for (key, value) in members {
        Reflect::set(&object, &(*key).into(), value)?;
    }
    Ok(object)
}

fn usages(names: &[&str]) -> Array {
    names.iter().map(|name| JsValue::from_str(name)).collect()
}

/// Imports secret bytes through a JS copy that is zero-filled afterwards.
async fn import_secret(
    format: &str,
    secret: &[u8],
    algorithm: &Object,
    key_usages: &[&str],
) -> Result<web_sys::CryptoKey, JsValue> {
    let copy = Uint8Array::new_with_length(u32::try_from(secret.len()).unwrap_or(u32::MAX));
    copy.copy_from(secret);
    let imported = match subtle()?.import_key_with_object(
        format,
        &copy,
        algorithm,
        false,
        &usages(key_usages),
    ) {
        Ok(promise) => JsFuture::from(promise).await,
        Err(error) => Err(error),
    };
    copy.fill(0, 0, copy.length());
    imported?.dyn_into::<web_sys::CryptoKey>()
}

fn bytes_of(value: &JsValue) -> Vec<u8> {
    Uint8Array::new(value).to_vec()
}

/// `crypto.subtle.getPublicKey(key, usages)`; web-sys 0.3.106 has no binding.
pub(crate) async fn get_public_key(
    key: &web_sys::CryptoKey,
) -> Result<web_sys::CryptoKey, JsValue> {
    let subtle = subtle()?;
    let method: Function = Reflect::get(&subtle, &"getPublicKey".into())?.dyn_into()?;
    let promise: js_sys::Promise = method
        .call2(&subtle, key, &usages(&["verify"]))?
        .dyn_into()?;
    JsFuture::from(promise).await?.dyn_into()
}

/// ML-DSA-65 signing and verification on WebCrypto.
#[derive(Clone, Default)]
pub(crate) struct WorkerMlDsa65;

/// A non-extractable WebCrypto signing key and the public key `getPublicKey`
/// derived from it.
pub(crate) struct WorkerMlDsa65SigningKey {
    key: SendWrapper<web_sys::CryptoKey>,
    public_key: Box<MlDsa65PublicKey>,
}

impl WorkerMlDsa65SigningKey {
    /// The WebCrypto handle, for the custody checks the test bundle runs on
    /// the production-style key.
    #[cfg(feature = "test-support")]
    pub(crate) fn crypto_key(&self) -> &web_sys::CryptoKey {
        &self.key
    }
}

impl MlDsa65SigningKey for WorkerMlDsa65SigningKey {
    fn public_key(&self) -> &MlDsa65PublicKey {
        &self.public_key
    }
}

async fn verify_ml_dsa_65_signature(
    public_key: &[u8],
    message: &[u8],
    signature: &[u8],
) -> Result<SignatureValidity, VerifyFailure> {
    let algorithm = algorithm(ML_DSA_65, &[]).map_err(|_| VerifyFailure::Crypto)?;
    let raw = Uint8Array::from(public_key);
    let key = JsFuture::from(
        subtle()
            .map_err(|_| VerifyFailure::Crypto)?
            .import_key_with_object("raw-public", &raw, &algorithm, false, &usages(&["verify"]))
            .map_err(|_| VerifyFailure::UnsupportedKey)?,
    )
    .await
    .map_err(|_| VerifyFailure::UnsupportedKey)?
    .dyn_into::<web_sys::CryptoKey>()
    .map_err(|_| VerifyFailure::UnsupportedKey)?;
    let verdict = JsFuture::from(
        subtle()
            .map_err(|_| VerifyFailure::Crypto)?
            .verify_with_object_and_u8_array_and_u8_array(&algorithm, &key, signature, message)
            .map_err(|_| VerifyFailure::Crypto)?,
    )
    .await
    .map_err(|_| VerifyFailure::Crypto)?;
    match verdict.as_bool() {
        Some(true) => Ok(SignatureValidity::Valid),
        Some(false) => Ok(SignatureValidity::Invalid),
        None => Err(VerifyFailure::Crypto),
    }
}

impl MlDsa65Verification for WorkerMlDsa65 {
    fn verify_ml_dsa_65(
        &self,
        public_key: &MlDsa65PublicKey,
        message: &[u8],
        signature: &MlDsa65Signature,
    ) -> impl Future<Output = Result<SignatureValidity, VerifyFailure>> + Send {
        let public_key = public_key.to_vec();
        let message = message.to_vec();
        let signature = signature.to_vec();
        SendFuture::new(async move {
            verify_ml_dsa_65_signature(&public_key, &message, &signature).await
        })
    }
}

async fn signing_key_from_seed(
    seed: Zeroizing<[u8; ML_DSA_65_SEED_BYTES]>,
) -> Result<WorkerMlDsa65SigningKey, MlDsa65SigningFailure> {
    let algorithm = algorithm(ML_DSA_65, &[]).map_err(|_| MlDsa65SigningFailure::Crypto)?;
    let key = import_secret("raw-seed", seed.as_slice(), &algorithm, &["sign"])
        .await
        .map_err(|_| MlDsa65SigningFailure::UnsupportedKey)?;
    let public = get_public_key(&key)
        .await
        .map_err(|_| MlDsa65SigningFailure::UnsupportedKey)?;
    let raw = JsFuture::from(
        subtle()
            .map_err(|_| MlDsa65SigningFailure::Crypto)?
            .export_key("raw-public", &public)
            .map_err(|_| MlDsa65SigningFailure::Crypto)?,
    )
    .await
    .map_err(|_| MlDsa65SigningFailure::Crypto)?;
    let public_key = <[u8; ML_DSA_65_PUBLIC_KEY_BYTES]>::try_from(bytes_of(&raw).as_slice())
        .map_err(|_| MlDsa65SigningFailure::Crypto)?;
    Ok(WorkerMlDsa65SigningKey {
        key: SendWrapper::new(key),
        public_key: Box::new(public_key),
    })
}

async fn sign_message(
    key: &web_sys::CryptoKey,
    message: &[u8],
) -> Result<MlDsa65Signature, MlDsa65SigningFailure> {
    let algorithm = algorithm(ML_DSA_65, &[]).map_err(|_| MlDsa65SigningFailure::Crypto)?;
    let signature = JsFuture::from(
        subtle()
            .map_err(|_| MlDsa65SigningFailure::Crypto)?
            .sign_with_object_and_u8_array(&algorithm, key, message)
            .map_err(|_| MlDsa65SigningFailure::Crypto)?,
    )
    .await
    .map_err(|_| MlDsa65SigningFailure::Crypto)?;
    <[u8; ML_DSA_65_SIGNATURE_BYTES]>::try_from(bytes_of(&signature).as_slice())
        .map_err(|_| MlDsa65SigningFailure::Crypto)
}

impl MlDsa65Signing for WorkerMlDsa65 {
    type SigningKey = WorkerMlDsa65SigningKey;

    fn generate_ml_dsa_65_seed(&self) -> Result<MlDsa65Seed, MlDsa65SigningFailure> {
        let mut seed = Zeroizing::new([0_u8; ML_DSA_65_SEED_BYTES]);
        crypto()
            .and_then(|crypto| crypto.get_random_values_with_u8_array(seed.as_mut_slice()))
            .map_err(|_| MlDsa65SigningFailure::RandomnessUnavailable)?;
        Ok(MlDsa65Seed::from_secret_bytes(seed))
    }

    fn ml_dsa_65_signing_key_from_seed(
        &self,
        seed: &MlDsa65Seed,
    ) -> impl Future<Output = Result<WorkerMlDsa65SigningKey, MlDsa65SigningFailure>> + Send {
        let seed = Zeroizing::new(*seed.expose_secret_bytes());
        SendFuture::new(signing_key_from_seed(seed))
    }

    fn sign_ml_dsa_65(
        &self,
        key: &WorkerMlDsa65SigningKey,
        message: &[u8],
    ) -> impl Future<Output = Result<MlDsa65Signature, MlDsa65SigningFailure>> + Send {
        let key = SendWrapper::new(key.key.0.clone());
        let message = message.to_vec();
        SendFuture::new(async move { sign_message(&key, &message).await })
    }
}

/// AES-256-GCM seed wrapping on WebCrypto.
#[derive(Clone, Default)]
pub(crate) struct WorkerSeedKeyWrap;

/// A non-extractable WebCrypto AES-GCM key.
pub(crate) struct WorkerKek(SendWrapper<web_sys::CryptoKey>);

fn aes_gcm_parameters(nonce: &[u8], aad: &[u8]) -> Result<Object, JsValue> {
    algorithm(
        "AES-GCM",
        &[
            ("iv", Uint8Array::from(nonce).into()),
            ("additionalData", Uint8Array::from(aad).into()),
            ("tagLength", AES_GCM_TAG_BITS.into()),
        ],
    )
}

async fn seal_with_nonce(
    kek: &web_sys::CryptoKey,
    seed: Zeroizing<[u8; ML_DSA_65_SEED_BYTES]>,
    nonce: [u8; AES_256_GCM_NONCE_BYTES],
    aad: &[u8],
) -> Result<WrappedSeed, KeyWrapFailure> {
    let parameters = aes_gcm_parameters(&nonce, aad).map_err(|_| KeyWrapFailure::Crypto)?;
    let sealed = JsFuture::from(
        subtle()
            .map_err(|_| KeyWrapFailure::Crypto)?
            .encrypt_with_object_and_u8_array(&parameters, kek, seed.as_slice())
            .map_err(|_| KeyWrapFailure::Crypto)?,
    )
    .await
    .map_err(|_| KeyWrapFailure::Crypto)?;
    let sealed =
        <[u8; WRAPPED_SEED_CIPHERTEXT_AND_TAG_BYTES]>::try_from(bytes_of(&sealed).as_slice())
            .map_err(|_| KeyWrapFailure::Crypto)?;
    Ok(WrappedSeed::from_parts(nonce, sealed))
}

async fn open_wrapped(
    kek: &web_sys::CryptoKey,
    wrapped: WrappedSeed,
    aad: &[u8],
) -> Result<MlDsa65Seed, KeyWrapFailure> {
    let parameters =
        aes_gcm_parameters(wrapped.nonce(), aad).map_err(|_| KeyWrapFailure::Crypto)?;
    // An authentication failure rejects with `OperationError`.
    let opened = JsFuture::from(
        subtle()
            .map_err(|_| KeyWrapFailure::Crypto)?
            .decrypt_with_object_and_u8_array(&parameters, kek, wrapped.ciphertext_and_tag())
            .map_err(|_| KeyWrapFailure::Crypto)?,
    )
    .await
    .map_err(|_| KeyWrapFailure::Unauthenticated)?;
    let plaintext = Uint8Array::new(&opened);
    if plaintext.length() as usize != ML_DSA_65_SEED_BYTES {
        plaintext.fill(0, 0, plaintext.length());
        return Err(KeyWrapFailure::Crypto);
    }
    let mut seed = Zeroizing::new([0_u8; ML_DSA_65_SEED_BYTES]);
    plaintext.copy_to(seed.as_mut_slice());
    plaintext.fill(0, 0, plaintext.length());
    Ok(MlDsa65Seed::from_secret_bytes(seed))
}

impl WorkerSeedKeyWrap {
    fn fresh_nonce() -> Result<[u8; AES_256_GCM_NONCE_BYTES], KeyWrapFailure> {
        let mut nonce = [0_u8; AES_256_GCM_NONCE_BYTES];
        crypto()
            .and_then(|crypto| crypto.get_random_values_with_u8_array(&mut nonce))
            .map_err(|_| KeyWrapFailure::RandomnessUnavailable)?;
        Ok(nonce)
    }
}

impl Aes256GcmKeyWrap for WorkerSeedKeyWrap {
    type Kek = WorkerKek;

    fn import_kek(
        &self,
        material: Aes256GcmKekMaterial,
    ) -> impl Future<Output = Result<WorkerKek, KeyWrapFailure>> + Send {
        SendFuture::new(async move {
            let algorithm = algorithm("AES-GCM", &[]).map_err(|_| KeyWrapFailure::Crypto)?;
            let key = import_secret(
                "raw",
                material.expose_secret_bytes(),
                &algorithm,
                &["encrypt", "decrypt"],
            )
            .await
            .map_err(|_| KeyWrapFailure::UnsupportedKey)?;
            Ok(WorkerKek(SendWrapper::new(key)))
        })
    }

    fn seal_seed(
        &self,
        kek: &WorkerKek,
        seed: &MlDsa65Seed,
        aad: &[u8],
    ) -> impl Future<Output = Result<WrappedSeed, KeyWrapFailure>> + Send {
        let kek = SendWrapper::new(kek.0.0.clone());
        let seed = Zeroizing::new(*seed.expose_secret_bytes());
        let aad = aad.to_vec();
        SendFuture::new(async move {
            let nonce = Self::fresh_nonce()?;
            seal_with_nonce(&kek, seed, nonce, &aad).await
        })
    }

    fn open_seed(
        &self,
        kek: &WorkerKek,
        wrapped: &WrappedSeed,
        aad: &[u8],
    ) -> impl Future<Output = Result<MlDsa65Seed, KeyWrapFailure>> + Send {
        let kek = SendWrapper::new(kek.0.0.clone());
        let wrapped = wrapped.clone();
        let aad = aad.to_vec();
        SendFuture::new(async move { open_wrapped(&kek, wrapped, &aad).await })
    }
}

#[cfg(feature = "test-support")]
impl fleet_runtime_ports::Aes256GcmKeyWrapFixedNonce for WorkerSeedKeyWrap {
    fn seal_seed_with_fixed_nonce(
        &self,
        kek: &WorkerKek,
        seed: &MlDsa65Seed,
        nonce: [u8; AES_256_GCM_NONCE_BYTES],
        aad: &[u8],
    ) -> impl Future<Output = Result<WrappedSeed, KeyWrapFailure>> + Send {
        let kek = SendWrapper::new(kek.0.0.clone());
        let seed = Zeroizing::new(*seed.expose_secret_bytes());
        let aad = aad.to_vec();
        SendFuture::new(async move { seal_with_nonce(&kek, seed, nonce, &aad).await })
    }
}

/// HMAC-SHA512 on WebCrypto.
#[derive(Clone, Default)]
pub(crate) struct WorkerHmacSha512;

/// A non-extractable WebCrypto HMAC key.
pub(crate) struct WorkerHmacSha512Key(SendWrapper<web_sys::CryptoKey>);

fn hmac_algorithm() -> Result<Object, JsValue> {
    algorithm("HMAC", &[("hash", "SHA-512".into())])
}

impl HmacSha512 for WorkerHmacSha512 {
    type Key = WorkerHmacSha512Key;

    fn import_hmac_sha512_key(
        &self,
        material: HmacSha512KeyMaterial,
    ) -> impl Future<Output = Result<WorkerHmacSha512Key, HmacFailure>> + Send {
        SendFuture::new(async move {
            let algorithm = hmac_algorithm().map_err(|_| HmacFailure::Crypto)?;
            let key = import_secret(
                "raw",
                material.expose_secret_bytes(),
                &algorithm,
                &["sign", "verify"],
            )
            .await
            .map_err(|_| HmacFailure::UnsupportedKey)?;
            Ok(WorkerHmacSha512Key(SendWrapper::new(key)))
        })
    }

    fn compute_hmac_sha512(
        &self,
        key: &WorkerHmacSha512Key,
        message: &[u8],
    ) -> impl Future<Output = Result<HmacSha512Tag, HmacFailure>> + Send {
        let key = SendWrapper::new(key.0.0.clone());
        let message = message.to_vec();
        SendFuture::new(async move {
            let algorithm = algorithm("HMAC", &[]).map_err(|_| HmacFailure::Crypto)?;
            let tag = JsFuture::from(
                subtle()
                    .map_err(|_| HmacFailure::Crypto)?
                    .sign_with_object_and_u8_array(&algorithm, &key, &message)
                    .map_err(|_| HmacFailure::Crypto)?,
            )
            .await
            .map_err(|_| HmacFailure::Crypto)?;
            HmacSha512Tag::try_from(bytes_of(&tag).as_slice()).map_err(|_| HmacFailure::Crypto)
        })
    }

    fn verify_hmac_sha512(
        &self,
        key: &WorkerHmacSha512Key,
        message: &[u8],
        tag: &[u8],
    ) -> impl Future<Output = Result<MacTagValidity, HmacFailure>> + Send {
        let key = SendWrapper::new(key.0.0.clone());
        let message = message.to_vec();
        let tag = tag.to_vec();
        SendFuture::new(async move {
            if tag.len() != HMAC_SHA512_TAG_BYTES {
                return Ok(MacTagValidity::Invalid);
            }
            let algorithm = algorithm("HMAC", &[]).map_err(|_| HmacFailure::Crypto)?;
            let verdict = JsFuture::from(
                subtle()
                    .map_err(|_| HmacFailure::Crypto)?
                    .verify_with_object_and_u8_array_and_u8_array(&algorithm, &key, &tag, &message)
                    .map_err(|_| HmacFailure::Crypto)?,
            )
            .await
            .map_err(|_| HmacFailure::Crypto)?;
            match verdict.as_bool() {
                Some(true) => Ok(MacTagValidity::Valid),
                Some(false) => Ok(MacTagValidity::Invalid),
                None => Err(HmacFailure::Crypto),
            }
        })
    }
}

const _: () = assert!(AES_256_GCM_TAG_BYTES * 8 == AES_GCM_TAG_BITS as usize);
