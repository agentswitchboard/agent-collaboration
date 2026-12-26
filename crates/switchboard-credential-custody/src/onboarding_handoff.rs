use crate::{
    custody_backend::MAX_SAFE_JS_INTEGER,
    error::CustodyError,
    handoff_identity::{
        ML_DSA_65_PUBLIC_KEY_BYTES, MachineHandoffSigningKey, signing_kid,
        verify_ml_dsa_65_signature,
    },
    sealed_envelope::{decrypt, derive_key, encode_lp_fields},
};
use aws_lc_rs::{
    digest::{SHA512, digest},
    kem::{DecapsulationKey, ML_KEM_768},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use std::{collections::BTreeMap, sync::Arc};
use switchboard_account_contracts::{
    AccountHarnessKind, CeremonyId, OnboardingChallenge, OnboardingMethod, SealedHandoffEnvelope,
    SignedDeviceCodeChallenge, valid_handoff_authorization_uri,
};
use workspace_ids::MachineId;
use zeroize::Zeroizing;

pub const ONBOARDING_ENVELOPE_ALGORITHM: &str = "ML-KEM-768+ML-DSA-65+HKDF-SHA512+AES-256-GCM-v2";
const TRANSCRIPT_VERSION: u8 = 2;
pub const ML_KEM_768_ENCAPSULATION_KEY_BYTES: usize = 1184;
pub const ML_KEM_768_CIPHERTEXT_BYTES: usize = 1088;
pub const ML_KEM_768_SHARED_SECRET_BYTES: usize = 32;
pub const MAX_PENDING_CEREMONIES: usize = 64;
pub const MAX_ONBOARDING_SECRET_BYTES: usize = 64 * 1024;

pub const fn account_harness_tag(harness: AccountHarnessKind) -> &'static str {
    match harness {
        AccountHarnessKind::Codex => "codex",
        AccountHarnessKind::Claude => "claude",
        AccountHarnessKind::Antigravity => "antigravity",
        AccountHarnessKind::GrokBuild => "grok",
        AccountHarnessKind::Cursor => "cursor",
    }
}

fn device_code_transcript(
    challenge: &SignedDeviceCodeChallenge,
) -> Result<Zeroizing<Vec<u8>>, CustodyError> {
    if !(1..=MAX_SAFE_JS_INTEGER).contains(&challenge.expires_at_ms) {
        return Err(CustodyError::InvalidTimestamp);
    }
    encode_lp_fields(
        b"switchboard.onboarding.device-code.v2\0",
        TRANSCRIPT_VERSION,
        &[
            String::from(challenge.ceremony_id).as_bytes(),
            challenge.machine_id.as_str().as_bytes(),
            account_harness_tag(challenge.harness).as_bytes(),
            challenge.kid.as_bytes(),
            challenge.verification_uri.as_bytes(),
            challenge.user_code.as_bytes(),
            &challenge.expires_at_ms.to_be_bytes(),
        ],
    )
    .map(Zeroizing::new)
}

pub fn sign_device_code_challenge(
    identity: &MachineHandoffSigningKey,
    ceremony_id: CeremonyId,
    machine_id: MachineId,
    harness: AccountHarnessKind,
    verification_uri: String,
    user_code: Zeroizing<String>,
    expires_at_ms: i64,
) -> Result<SignedDeviceCodeChallenge, CustodyError> {
    let mut challenge = SignedDeviceCodeChallenge {
        ceremony_id,
        machine_id,
        harness,
        verification_uri,
        user_code,
        expires_at_ms,
        kid: identity.kid().to_owned(),
        ml_dsa_65_signature_b64: String::new(),
    };
    let signature = identity.sign_challenge(&device_code_transcript(&challenge)?)?;
    challenge.ml_dsa_65_signature_b64 = STANDARD.encode(signature);
    Ok(challenge)
}

/// The caller checks the expected ceremony, machine, harness and expiry
/// before displaying the authenticated code.
pub fn verify_device_code_challenge(
    machine_public_key: &[u8; ML_DSA_65_PUBLIC_KEY_BYTES],
    challenge: &SignedDeviceCodeChallenge,
) -> Result<(), CustodyError> {
    if challenge.kid != signing_kid(machine_public_key) {
        return Err(CustodyError::InvalidSignature);
    }
    verify_ml_dsa_65_signature(
        machine_public_key,
        &device_code_transcript(challenge)?,
        &decode_fixed(&challenge.ml_dsa_65_signature_b64)?,
    )
}

pub fn onboarding_method_tag(method: OnboardingMethod) -> &'static str {
    match method {
        OnboardingMethod::DeviceCode => "device_code",
        OnboardingMethod::BrowserCodePaste => "browser_code_paste",
        OnboardingMethod::SetupToken => "setup_token",
        OnboardingMethod::NativeApiKey => "native_api_key",
    }
}

pub struct OnboardingSecretPlaintext(Zeroizing<String>);
impl OnboardingSecretPlaintext {
    pub fn expose_secret(&self) -> &str {
        &self.0
    }
}
impl std::fmt::Debug for OnboardingSecretPlaintext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[redacted]")
    }
}

struct HandoffContext {
    ceremony_id: CeremonyId,
    machine_id: MachineId,
    harness: AccountHarnessKind,
    kid: String,
    method: OnboardingMethod,
    authorization_uri: Option<String>,
    expires_at_ms: i64,
    ek: [u8; ML_KEM_768_ENCAPSULATION_KEY_BYTES],
}

impl HandoffContext {
    fn encode(&self, domain: &[u8], ciphertext: Option<&[u8]>) -> Result<Vec<u8>, CustodyError> {
        let id = String::from(self.ceremony_id);
        let expiry = self.expires_at_ms.to_be_bytes();
        let mut fields = vec![
            ONBOARDING_ENVELOPE_ALGORITHM.as_bytes(),
            id.as_bytes(),
            self.machine_id.as_str().as_bytes(),
            account_harness_tag(self.harness).as_bytes(),
            self.kid.as_bytes(),
            onboarding_method_tag(self.method).as_bytes(),
            self.authorization_uri
                .as_deref()
                .unwrap_or_default()
                .as_bytes(),
            &expiry,
            &self.ek,
        ];
        if let Some(bytes) = ciphertext {
            fields.push(bytes);
        }
        encode_lp_fields(domain, TRANSCRIPT_VERSION, &fields)
    }
    fn challenge_transcript(&self) -> Result<Vec<u8>, CustodyError> {
        self.encode(b"switchboard.onboarding.challenge.v2\0", None)
    }
    fn envelope_aad(&self, ciphertext: &[u8]) -> Result<Vec<u8>, CustodyError> {
        self.encode(
            b"switchboard.onboarding.envelope-aad.v2\0",
            Some(ciphertext),
        )
    }
    fn key_info(&self, ciphertext: &[u8]) -> Result<Vec<u8>, CustodyError> {
        encode_lp_fields(
            b"switchboard.onboarding.aead-key.v2\0",
            TRANSCRIPT_VERSION,
            &[
                ONBOARDING_ENVELOPE_ALGORITHM.as_bytes(),
                String::from(self.ceremony_id).as_bytes(),
                self.machine_id.as_str().as_bytes(),
                account_harness_tag(self.harness).as_bytes(),
                ciphertext,
            ],
        )
    }
    fn aead_key(
        &self,
        shared_secret: &[u8],
        ciphertext: &[u8],
    ) -> Result<Zeroizing<[u8; 32]>, CustodyError> {
        if shared_secret.len() != ML_KEM_768_SHARED_SECRET_BYTES {
            return Err(CustodyError::Crypto);
        }
        let mut secret = Zeroizing::new([0; ML_KEM_768_SHARED_SECRET_BYTES]);
        secret.copy_from_slice(shared_secret);
        let salt = digest(&SHA512, &self.challenge_transcript()?);
        let info = self.key_info(ciphertext)?;
        derive_key(secret.as_ref(), salt.as_ref(), &info)
    }
}

fn decode_bounded(value: &str, max: usize) -> Result<Vec<u8>, CustodyError> {
    if value.len() > max.div_ceil(3) * 4 {
        return Err(CustodyError::InvalidEnvelope);
    }
    let bytes = STANDARD
        .decode(value)
        .map_err(|_| CustodyError::InvalidEnvelope)?;
    if bytes.len() > max {
        return Err(CustodyError::InvalidEnvelope);
    }
    Ok(bytes)
}
fn decode_fixed<const N: usize>(value: &str) -> Result<[u8; N], CustodyError> {
    decode_bounded(value, N)?
        .try_into()
        .map_err(|_| CustodyError::InvalidEnvelope)
}

struct PendingHandoffCeremony {
    context: HandoffContext,
    private_key: DecapsulationKey,
}

pub struct OnboardingEnvelopeOpener {
    identity: Arc<MachineHandoffSigningKey>,
    pending: BTreeMap<CeremonyId, PendingHandoffCeremony>,
}

impl OnboardingEnvelopeOpener {
    pub fn new(identity: Arc<MachineHandoffSigningKey>) -> Self {
        Self {
            identity,
            pending: BTreeMap::new(),
        }
    }
    pub fn pending_count(&self) -> usize {
        self.pending.len()
    }
    pub fn cancel_ceremony(&mut self, ceremony_id: CeremonyId) -> bool {
        self.pending.remove(&ceremony_id).is_some()
    }
    pub fn purge_expired(&mut self, now_ms: i64) -> usize {
        let before = self.pending.len();
        self.pending
            .retain(|_, entry| now_ms < entry.context.expires_at_ms);
        before - self.pending.len()
    }
    #[expect(
        clippy::too_many_arguments,
        reason = "the caller supplies the signed ceremony fields and the current time separately"
    )]
    pub fn begin_ceremony(
        &mut self,
        ceremony_id: CeremonyId,
        machine_id: MachineId,
        harness: AccountHarnessKind,
        method: OnboardingMethod,
        authorization_uri: Option<String>,
        expires_at_ms: i64,
        now_ms: i64,
    ) -> Result<OnboardingChallenge, CustodyError> {
        self.purge_expired(now_ms);
        if !(1..=MAX_SAFE_JS_INTEGER).contains(&expires_at_ms) {
            return Err(CustodyError::InvalidTimestamp);
        }
        if now_ms >= expires_at_ms {
            return Err(CustodyError::CeremonyExpired);
        }
        if self.pending.contains_key(&ceremony_id) {
            return Err(CustodyError::CeremonyAlreadyActive);
        }
        if self.pending.len() >= MAX_PENDING_CEREMONIES {
            return Err(CustodyError::CeremonyLimitReached);
        }
        if !valid_handoff_authorization_uri(method, authorization_uri.as_deref()) {
            return Err(CustodyError::InvalidAuthorizationUri);
        }
        let private_key =
            DecapsulationKey::generate(&ML_KEM_768).map_err(|_| CustodyError::Crypto)?;
        let public = private_key
            .encapsulation_key()
            .and_then(|key| key.key_bytes())
            .map_err(|_| CustodyError::Crypto)?;
        let context = HandoffContext {
            ceremony_id,
            machine_id: machine_id.clone(),
            harness,
            kid: self.identity.kid().to_owned(),
            method,
            authorization_uri: authorization_uri.clone(),
            expires_at_ms,
            ek: public
                .as_ref()
                .try_into()
                .map_err(|_| CustodyError::Crypto)?,
        };
        let signature = self
            .identity
            .sign_challenge(&context.challenge_transcript()?)?;
        let challenge = OnboardingChallenge::SealedMachineHandoff {
            ceremony_id,
            machine_id,
            harness,
            kid: context.kid.clone(),
            method,
            authorization_uri,
            expires_at_ms,
            algorithm: ONBOARDING_ENVELOPE_ALGORITHM.to_owned(),
            ephemeral_ml_kem_768_ek_b64: STANDARD.encode(context.ek.as_slice()),
            ml_dsa_65_signature_b64: STANDARD.encode(signature.as_slice()),
        };
        self.pending.insert(
            ceremony_id,
            PendingHandoffCeremony {
                context,
                private_key,
            },
        );
        Ok(challenge)
    }

    pub fn open_envelope(
        &mut self,
        envelope: &SealedHandoffEnvelope,
        now_ms: i64,
    ) -> Result<OnboardingSecretPlaintext, CustodyError> {
        // Remove before parsing: every attempt spends the decapsulation key.
        let PendingHandoffCeremony {
            context,
            private_key,
        } = self
            .pending
            .remove(&envelope.ceremony_id)
            .ok_or(CustodyError::CeremonyNotFound)?;
        if now_ms >= context.expires_at_ms {
            return Err(CustodyError::CeremonyExpired);
        }
        if envelope.algorithm != ONBOARDING_ENVELOPE_ALGORITHM {
            return Err(CustodyError::UnsupportedAlgorithm);
        }
        let ciphertext = decode_fixed::<ML_KEM_768_CIPHERTEXT_BYTES>(&envelope.kem_ciphertext_b64)?;
        let nonce = decode_fixed::<12>(&envelope.nonce_b64)?;
        let sealed = decode_bounded(
            &envelope.aead_ciphertext_b64,
            MAX_ONBOARDING_SECRET_BYTES + 16,
        )?;
        if sealed.len() <= 16 {
            return Err(CustodyError::InvalidEnvelope);
        }
        let shared = private_key
            .decapsulate(ciphertext.as_slice().into())
            .map_err(|_| CustodyError::InvalidEnvelope)?;
        drop(private_key);
        let key = context.aead_key(shared.as_ref(), &ciphertext)?;
        drop(shared);
        let plaintext = decrypt(&key, nonce, &context.envelope_aad(&ciphertext)?, &sealed)?;
        let text = std::str::from_utf8(&plaintext).map_err(|_| CustodyError::InvalidSecret)?;
        if text.is_empty()
            || text.chars().any(char::is_control)
            || text.len() > MAX_ONBOARDING_SECRET_BYTES
        {
            return Err(CustodyError::InvalidSecret);
        }
        Ok(OnboardingSecretPlaintext(Zeroizing::new(text.to_owned())))
    }
}

#[cfg(any(test, feature = "test-support"))]
pub fn seal_onboarding_secret_for_challenge(
    machine_public_key: &[u8; ML_DSA_65_PUBLIC_KEY_BYTES],
    challenge: &OnboardingChallenge,
    secret: &str,
) -> Result<SealedHandoffEnvelope, CustodyError> {
    use crate::sealed_envelope::{encrypt, random_bytes};
    use aws_lc_rs::kem::EncapsulationKey;
    let OnboardingChallenge::SealedMachineHandoff {
        ceremony_id,
        machine_id,
        harness,
        kid,
        method,
        authorization_uri,
        expires_at_ms,
        algorithm,
        ephemeral_ml_kem_768_ek_b64,
        ml_dsa_65_signature_b64,
    } = challenge
    else {
        return Err(CustodyError::UnsupportedAlgorithm);
    };
    if algorithm != ONBOARDING_ENVELOPE_ALGORITHM {
        return Err(CustodyError::UnsupportedAlgorithm);
    }
    if !(1..=MAX_SAFE_JS_INTEGER).contains(expires_at_ms) {
        return Err(CustodyError::InvalidTimestamp);
    }
    if !valid_handoff_authorization_uri(*method, authorization_uri.as_deref()) {
        return Err(CustodyError::InvalidAuthorizationUri);
    }
    if kid != &signing_kid(machine_public_key) {
        return Err(CustodyError::InvalidSignature);
    }
    if secret.is_empty() || secret.len() > MAX_ONBOARDING_SECRET_BYTES {
        return Err(CustodyError::InvalidSecret);
    }
    let context = HandoffContext {
        ceremony_id: *ceremony_id,
        machine_id: machine_id.clone(),
        harness: *harness,
        kid: kid.clone(),
        method: *method,
        authorization_uri: authorization_uri.clone(),
        expires_at_ms: *expires_at_ms,
        ek: decode_fixed(ephemeral_ml_kem_768_ek_b64)?,
    };
    verify_ml_dsa_65_signature(
        machine_public_key,
        &context.challenge_transcript()?,
        &decode_fixed(ml_dsa_65_signature_b64)?,
    )?;
    let public =
        EncapsulationKey::new(&ML_KEM_768, &context.ek).map_err(|_| CustodyError::InvalidKey)?;
    let (ciphertext, shared) = public.encapsulate().map_err(|_| CustodyError::Crypto)?;
    let key = context.aead_key(shared.as_ref(), ciphertext.as_ref())?;
    let nonce = *random_bytes::<12>()?;
    let sealed = encrypt(
        &key,
        nonce,
        &context.envelope_aad(ciphertext.as_ref())?,
        secret.as_bytes(),
    )?;
    Ok(SealedHandoffEnvelope {
        ceremony_id: *ceremony_id,
        algorithm: algorithm.clone(),
        kem_ciphertext_b64: STANDARD.encode(ciphertext.as_ref()),
        nonce_b64: STANDARD.encode(nonce),
        aead_ciphertext_b64: STANDARD.encode(sealed),
    })
}

#[cfg(test)]
#[path = "onboarding_handoff_test.rs"]
mod tests;
