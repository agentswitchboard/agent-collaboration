use super::IssuerSignatureVerifier;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use fleet_contracts::IssuerKeysUnavailable;
use fleet_contracts::IssuerSignatureRefusal;
use fleet_runtime_ports::{Clock, SyncTime};
use fleet_runtime_ports::{
    IssuerKeySource, KeyFetchFailure, MlDsa65Verification, RawJwks, SignatureValidity,
    VerifyFailure,
};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

struct FixedClock;

impl Clock for FixedClock {
    fn now(&self) -> SyncTime {
        SyncTime::from_unix_millis(1_793_462_400_000)
    }
}

struct ControlledSource {
    answer: Result<Vec<u8>, KeyFetchFailure>,
    calls: AtomicUsize,
}

impl IssuerKeySource for ControlledSource {
    fn configured_source(&self) -> &str {
        "https://configured.example.invalid/jwks"
    }

    async fn fetch_issuer_keys(&self) -> Result<RawJwks, KeyFetchFailure> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        match &self.answer {
            Ok(body) => Ok(RawJwks {
                body: body.clone(),
                cache_control: None,
            }),
            Err(reason) => Err(*reason),
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
struct SignatureInvocation {
    public_key: Vec<u8>,
    signed: Vec<u8>,
    signature: Vec<u8>,
}

#[derive(Clone)]
struct RecordingCrypto {
    verdict: Result<SignatureValidity, VerifyFailure>,
    inputs: Arc<Mutex<Vec<SignatureInvocation>>>,
}

impl MlDsa65Verification for RecordingCrypto {
    async fn verify_ml_dsa_65(
        &self,
        public_key: &fleet_runtime_ports::MlDsa65PublicKey,
        signed: &[u8],
        signature: &fleet_runtime_ports::MlDsa65Signature,
    ) -> Result<SignatureValidity, VerifyFailure> {
        self.inputs
            .lock()
            .map_err(|_| VerifyFailure::Crypto)?
            .push(SignatureInvocation {
                public_key: public_key.to_vec(),
                signed: signed.to_vec(),
                signature: signature.to_vec(),
            });
        self.verdict
    }
}

fn test_verifier(
    answer: Result<Vec<u8>, KeyFetchFailure>,
    verdict: Result<SignatureValidity, VerifyFailure>,
) -> IssuerSignatureVerifier<RecordingCrypto, ControlledSource> {
    IssuerSignatureVerifier::new(
        RecordingCrypto {
            verdict,
            inputs: Arc::default(),
        },
        ControlledSource {
            answer,
            calls: AtomicUsize::new(0),
        },
        Arc::default(),
        Arc::new(FixedClock),
    )
}

fn published_keys() -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({
        "key_set_order":{"restore_epoch":0,"generation":1},"keys":[{
            "kid":"019f0000-0000-7000-8000-00000000aa07", "kty":"AKP","alg":"ML-DSA-65","use":"sig","pub":URL_SAFE_NO_PAD.encode([7_u8; 1952])
        }]
    }))
    .unwrap()
}

// The crypto capability is controlled here. This checks composition, not ML-DSA-65.
// A changed key, reconstructed signed bytes or altered signature must be visible.
#[tokio::test]
async fn issuer_signature_preserves_the_selected_key_and_original_signed_bytes() {
    let verifier = test_verifier(Ok(published_keys()), Ok(SignatureValidity::Valid));

    let result = verifier
        .verify(
            "019f0000-0000-7000-8000-00000000aa07",
            b"original.header-and-claims",
            &[2; 3309],
        )
        .await;

    assert_eq!(result, Ok(SignatureValidity::Valid));
    assert_eq!(
        *verifier.platform.inputs.lock().unwrap(),
        vec![SignatureInvocation {
            public_key: vec![7; 1952],
            signed: b"original.header-and-claims".to_vec(),
            signature: vec![2; 3309],
        }]
    );
}

#[tokio::test]
async fn issuer_signature_keeps_invalid_separate_from_unavailable_crypto() {
    for (verdict, expected) in [
        (
            Ok(SignatureValidity::Invalid),
            Ok(SignatureValidity::Invalid),
        ),
        (
            Err(VerifyFailure::Crypto),
            Err(IssuerSignatureRefusal::Crypto {
                reason: VerifyFailure::Crypto,
            }),
        ),
        (
            Err(VerifyFailure::UnsupportedKey),
            Err(IssuerSignatureRefusal::Crypto {
                reason: VerifyFailure::UnsupportedKey,
            }),
        ),
    ] {
        let verifier = test_verifier(Ok(published_keys()), verdict);

        let result = verifier
            .verify(
                "019f0000-0000-7000-8000-00000000aa07",
                b"signed",
                &vec![2; 3309],
            )
            .await;

        assert_eq!(result, expected);
    }
}

#[tokio::test]
async fn issuer_signature_refuses_empty_or_unknown_key_without_crypto() {
    for (key_id, expected_fetches) in [("", 0), ("019f0000-0000-7000-8000-00000000aa08", 1)] {
        let verifier = test_verifier(Ok(published_keys()), Ok(SignatureValidity::Valid));

        let result = verifier.verify(key_id, b"signed", &vec![2; 3309]).await;

        assert_eq!(result, Ok(SignatureValidity::Invalid));
        assert_eq!(
            verifier.source.calls.load(Ordering::SeqCst),
            expected_fetches
        );
        assert!(verifier.platform.inputs.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn issuer_signature_does_not_guess_a_verdict_when_key_fetch_fails() {
    for reason in [
        KeyFetchFailure::Unreachable,
        KeyFetchFailure::BadResponse { status: 503 },
    ] {
        let verifier = test_verifier(Err(reason), Ok(SignatureValidity::Valid));

        let result = verifier
            .verify(
                "019f0000-0000-7000-8000-00000000aa07",
                b"signed",
                &vec![2; 3309],
            )
            .await;

        assert_eq!(
            result,
            Err(IssuerSignatureRefusal::Keys(IssuerKeysUnavailable::Fetch {
                reason
            }))
        );
        assert!(verifier.platform.inputs.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn issuer_signature_does_not_use_a_malformed_key_set() {
    let verifier = test_verifier(
        Ok(br#"{"key_set_order":{"restore_epoch":0,"generation":1},"keys":[{}]}"#.to_vec()),
        Ok(SignatureValidity::Valid),
    );

    let result = verifier
        .verify(
            "019f0000-0000-7000-8000-00000000aa07",
            b"signed",
            &vec![2; 3309],
        )
        .await;

    assert_eq!(
        result,
        Err(IssuerSignatureRefusal::Keys(
            IssuerKeysUnavailable::MalformedKeySet
        ))
    );
    assert!(verifier.platform.inputs.lock().unwrap().is_empty());
}

#[tokio::test]
async fn wrong_signature_size_never_calls_the_source_or_crypto() {
    let verifier = test_verifier(Ok(published_keys()), Ok(SignatureValidity::Valid));
    for size in [0, 64, 3308, 3310] {
        assert_eq!(
            verifier
                .verify(
                    "019f0000-0000-7000-8000-00000000aa07",
                    b"signed",
                    &vec![1; size]
                )
                .await,
            Ok(SignatureValidity::Invalid)
        );
    }
    assert_eq!(verifier.source.calls.load(Ordering::SeqCst), 0);
    assert!(verifier.platform.inputs.lock().unwrap().is_empty());
}
