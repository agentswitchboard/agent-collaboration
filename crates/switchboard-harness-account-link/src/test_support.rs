//! A browser-side test peer that checks the actual signed wire challenge.
use crate::{
    Failure,
    wire_mapping::{harness, method, text},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use central_link_protocol::person_link_rpc::{
    HandoffAlgorithmWire, OnboardingChallengeWire as Wire, SealedHandoffEnvelopeWire,
};
use switchboard_account_contracts::{OnboardingChallenge, SignedDeviceCodeChallenge};
use switchboard_credential_custody::{
    seal_onboarding_secret_for_challenge, verify_device_code_challenge,
};

pub fn answer(
    public_key: &str,
    challenge: &Wire,
    code: &str,
) -> Result<Option<SealedHandoffEnvelopeWire>, Failure> {
    let public = STANDARD
        .decode(public_key)
        .map_err(|_| Failure::Custody)?
        .try_into()
        .map_err(|_| Failure::Custody)?;
    match challenge {
        Wire::SignedDeviceCode {
            ceremony_id,
            machine_id,
            harness: kind,
            kid,
            verification_uri,
            user_code,
            expires_at_ms,
            ml_dsa_65_signature_b64,
        } => {
            let signed = SignedDeviceCodeChallenge {
                ceremony_id: text(ceremony_id.as_str())?,
                machine_id: machine_id.clone(),
                harness: harness(*kind),
                kid: kid.as_str().into(),
                verification_uri: verification_uri.clone(),
                user_code: zeroize::Zeroizing::new(user_code.as_str().into()),
                expires_at_ms: expires_at_ms.0,
                ml_dsa_65_signature_b64: ml_dsa_65_signature_b64.as_str().into(),
            };
            verify_device_code_challenge(&public, &signed).map_err(|_| Failure::Rejected)?;
            Ok(None)
        }
        Wire::SealedMachineHandoff {
            ceremony_id,
            machine_id,
            harness: kind,
            kid,
            method: tag,
            authorization_uri,
            expires_at_ms,
            ephemeral_ml_kem_768_ek_b64,
            ml_dsa_65_signature_b64,
            ..
        } => {
            let local = OnboardingChallenge::SealedMachineHandoff {
                ceremony_id: text(ceremony_id.as_str())?,
                machine_id: machine_id.clone(),
                harness: harness(*kind),
                kid: kid.as_str().into(),
                method: method(*tag),
                authorization_uri: authorization_uri.clone(),
                expires_at_ms: expires_at_ms.0,
                algorithm: switchboard_credential_custody::ONBOARDING_ENVELOPE_ALGORITHM.into(),
                ephemeral_ml_kem_768_ek_b64: ephemeral_ml_kem_768_ek_b64.as_str().into(),
                ml_dsa_65_signature_b64: ml_dsa_65_signature_b64.as_str().into(),
            };
            let envelope = seal_onboarding_secret_for_challenge(&public, &local, code)
                .map_err(|_| Failure::Rejected)?;
            Ok(Some(SealedHandoffEnvelopeWire {
                ceremony_id: ceremony_id.clone(),
                algorithm: HandoffAlgorithmWire::V2,
                kem_ciphertext_b64: text(envelope.kem_ciphertext_b64)?,
                nonce_b64: text(envelope.nonce_b64)?,
                aead_ciphertext_b64: text(envelope.aead_ciphertext_b64)?,
            }))
        }
        Wire::LocalCliInstruction { .. } => Err(Failure::UnsupportedMethod),
    }
}
