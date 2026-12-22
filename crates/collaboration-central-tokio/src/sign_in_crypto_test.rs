use super::NativeEs256;
use crate::runtime_crypto::NativeMlDsa65;
use aws_lc_rs::{
    rand::SystemRandom,
    signature::{
        ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair, ML_DSA_65_SIGNING, PqdsaKeyPair,
    },
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use fleet_runtime_ports::{
    Es256Verification, MlDsa65Verification, ProofJwk, SignatureValidity, VerifyFailure,
};

type TestResult = Result<(), Box<dyn std::error::Error + Send + Sync>>;

#[expect(
    clippy::panic_in_result_fn,
    reason = "Assertions check real signature outcomes while fixture errors propagate."
)]
#[tokio::test]
async fn ml_dsa_65_rejects_a_changed_message_and_an_unpublished_signer() -> TestResult {
    // Arrange: fixed public test fixture seeds, never deployment keys.
    let signer = PqdsaKeyPair::from_seed(&ML_DSA_65_SIGNING, &[7; 32])
        .map_err(|_| "fixture ML-DSA-65 key")?;
    let other_signer = PqdsaKeyPair::from_seed(&ML_DSA_65_SIGNING, &[8; 32])
        .map_err(|_| "fixture second ML-DSA-65 key")?;
    let message = b"signed organization statement";
    let mut signature = vec![0; fleet_runtime_ports::ML_DSA_65_SIGNATURE_BYTES];
    signer
        .sign(message, &mut signature)
        .map_err(|_| "fixture signature")?;
    let signature: &fleet_runtime_ports::MlDsa65Signature = signature.as_slice().try_into()?;
    let key = signer.public_key().as_ref().try_into()?;
    let other_key = other_signer.public_key().as_ref().try_into()?;

    // Act / Assert: these outcomes fail if the adapter ignores signatures.
    assert_eq!(
        NativeMlDsa65
            .verify_ml_dsa_65(key, message, signature)
            .await,
        Ok(SignatureValidity::Valid)
    );
    assert_eq!(
        NativeMlDsa65
            .verify_ml_dsa_65(key, b"changed", signature)
            .await,
        Ok(SignatureValidity::Invalid)
    );
    assert_eq!(
        NativeMlDsa65
            .verify_ml_dsa_65(other_key, message, signature)
            .await,
        Ok(SignatureValidity::Invalid)
    );
    Ok(())
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "Assertions check fixed-width ES256 proof outcomes while fixture errors propagate."
)]
#[tokio::test]
async fn es256_verifies_fixed_width_proofs_and_refuses_tampering() -> TestResult {
    // Arrange: the signer produces the JWS fixed-width signature the host accepts.
    let random = SystemRandom::new();
    let document = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &random)
        .map_err(|_| "fixture P-256 document")?;
    let signer = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, document.as_ref())
        .map_err(|_| "fixture P-256 signer")?;
    let public_key = signer.public_key().as_ref();
    let key = ProofJwk {
        kty: "EC".into(),
        crv: "P-256".into(),
        x: URL_SAFE_NO_PAD.encode(public_key.get(1..33).ok_or("fixture X")?),
        y: URL_SAFE_NO_PAD.encode(public_key.get(33..65).ok_or("fixture Y")?),
    };
    let message = b"signed DPoP proof";
    let signature = signer.sign(&random, message).map_err(|_| "fixture proof")?;

    // Act / Assert: both acceptance and rejection go through AWS-LC verification.
    assert_eq!(
        NativeEs256
            .verify_es256(&key, message, signature.as_ref())
            .await,
        Ok(SignatureValidity::Valid)
    );
    assert_eq!(
        NativeEs256
            .verify_es256(&key, b"changed", signature.as_ref())
            .await,
        Ok(SignatureValidity::Invalid)
    );
    let malformed = ProofJwk {
        x: "!".into(),
        ..key
    };
    assert_eq!(
        NativeEs256
            .verify_es256(&malformed, message, signature.as_ref())
            .await,
        Err(VerifyFailure::UnsupportedKey)
    );
    Ok(())
}
