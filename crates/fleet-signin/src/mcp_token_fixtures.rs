use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use fleet_runtime_ports::{Clock, Ed25519Verification, IssuerKeySource, SignatureValidity};
use fleet_runtime_ports::{KeyFetchFailure, RawJwks, SyncTime, VerifyFailure};
use ring::signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey};
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};

pub(crate) const ORG: &str = "019f0000-0000-7000-8000-00000000c701";
pub(crate) const SPACE: &str = "019f0000-0000-7000-8000-00000000c702";
pub(crate) const ID: &str = "019f0000-0000-7000-8000-00000000c703";
pub(crate) const OTHER: &str = "019f0000-0000-7000-8000-00000000c704";
pub(crate) const ISSUER: &str = "https://signin.example.invalid";
pub(crate) const NOW: i64 = 1_900_000_000;

pub(crate) struct TestClock(pub(crate) AtomicI64);
impl Clock for TestClock {
    fn now(&self) -> SyncTime {
        SyncTime::from_unix_millis(self.0.load(Ordering::SeqCst) * 1000)
    }
}

pub(crate) struct TestKeys {
    pub(crate) fetches: Arc<AtomicUsize>,
    pub(crate) clock: Arc<TestClock>,
    pub(crate) receipt: Option<i64>,
    pub(crate) jwks: Value,
}

impl IssuerKeySource for TestKeys {
    fn configured_source(&self) -> &str {
        "https://signin.example.invalid/keys"
    }

    async fn fetch_issuer_keys(&self) -> Result<RawJwks, KeyFetchFailure> {
        self.fetches.fetch_add(1, Ordering::SeqCst);
        self.clock.0.store(
            self.receipt.ok_or(KeyFetchFailure::Unreachable)?,
            Ordering::SeqCst,
        );
        Ok(RawJwks {
            body: serde_json::to_vec(&self.jwks).unwrap(),
            cache_control: None,
        })
    }
}

#[derive(Clone)]
pub(crate) struct TestCrypto;
impl Ed25519Verification for TestCrypto {
    async fn verify_ed25519(
        &self,
        public: &[u8],
        signed: &[u8],
        signature: &[u8],
    ) -> Result<SignatureValidity, VerifyFailure> {
        Ok(
            if UnparsedPublicKey::new(&ED25519, public)
                .verify(signed, signature)
                .is_ok()
            {
                SignatureValidity::Valid
            } else {
                SignatureValidity::Invalid
            },
        )
    }
}

/// The issuer key set that publishes the fixture signing key as `portal`.
pub(crate) fn test_jwks() -> Value {
    let public = URL_SAFE_NO_PAD.encode(key().public_key().as_ref());
    json!({"keys":[{"kid":"portal","kty":"OKP","crv":"Ed25519","x":public}]})
}

fn key() -> Ed25519KeyPair {
    Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap()
}

pub(crate) fn header() -> Value {
    json!({"typ":"at+jwt","alg":"EdDSA","kid":"portal"})
}

pub(crate) fn sign(header: &Value, claims: &Value) -> String {
    let input = format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(header.to_string()),
        URL_SAFE_NO_PAD.encode(claims.to_string())
    );
    format!(
        "{input}.{}",
        URL_SAFE_NO_PAD.encode(key().sign(input.as_bytes()).as_ref())
    )
}
