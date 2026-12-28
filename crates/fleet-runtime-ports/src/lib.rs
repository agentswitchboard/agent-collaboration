//! Host capabilities for FleetRuntime, their leaf values, and pure storage
//! helpers. The ports stay independent of Tokio and Cloudflare.
#![forbid(unsafe_code)]

mod central_observer;
mod central_store;
mod hmac_sha512;
mod issuer_key_source;
mod key_wrap;
mod ml_dsa_65;
mod signature_crypto;
mod time_and_ids;
mod workspace_stores;

pub use central_engine_model::{DueEntry, DueListKind, DueListQuery, DueRow, EngineTime};
pub use central_observer::{Observer, SkippedStoredRows, log_safe_identifier};
pub use central_store::CentralStore;
pub use hmac_sha512::{
    EmptyHmacKey, HMAC_SHA512_TAG_BYTES, HmacFailure, HmacSha512, HmacSha512KeyMaterial,
    HmacSha512Tag, MacTagValidity,
};
pub use issuer_key_source::{IssuerKeySource, KeyFetchFailure, RawJwks};
#[cfg(feature = "test-support")]
pub use key_wrap::Aes256GcmKeyWrapFixedNonce;
pub use key_wrap::{
    AES_256_GCM_KEY_BYTES, AES_256_GCM_NONCE_BYTES, AES_256_GCM_TAG_BYTES, Aes256GcmKekMaterial,
    Aes256GcmKeyWrap, KeyWrapFailure, WRAPPED_SEED_CIPHERTEXT_AND_TAG_BYTES, WrappedSeed,
};
pub use ml_dsa_65::{
    ML_DSA_65_PUBLIC_KEY_BYTES, ML_DSA_65_SEED_BYTES, ML_DSA_65_SIGNATURE_BYTES, MlDsa65PublicKey,
    MlDsa65Seed, MlDsa65Signature, MlDsa65Signing, MlDsa65SigningFailure, MlDsa65SigningKey,
    MlDsa65Verification,
};
pub use signature_crypto::{
    Ed25519Verification, Es256Verification, ProofJwk, SignatureValidity, VerifyFailure,
};
pub use time_and_ids::{Clock, IdSource, SyncTime, canonical_uuid_v7, uuid_v7};
pub use workspace_stores::WorkspaceStores;

pub mod guarded_statements;
pub mod stored_values;
pub mod workspace_decode_error;
