//! Independent native sender for the two Central integration runners. Only the
//! public challenge and envelope cross the sockets. The canary stays with the scanner.
use aws_lc_rs::{
    aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey},
    digest::{SHA512, digest},
    hkdf,
    kem::{DecapsulationKey, ML_KEM_768},
    rand::{SecureRandom, SystemRandom},
    signature::{KeyPair, ML_DSA_65_SIGNING, PqdsaKeyPair},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use central_link_protocol::{
    harness_accounts_mac_rpc::{BeginMachineOnboarding, HarnessMachineTarget},
    person_link_rpc::{
        HandoffAlgorithmWire, HarnessAccountKindWire, MachineHandoffPublicKeyWire,
        MachineKeyIdWire, MlDsaSignature, OnboardingChallengeWire, OnboardingMethodWire,
        SealedHandoffEnvelopeWire,
    },
};
use collaboration_central_conformance::{
    ConformanceResult as Result,
    harness_accounts_scenarios::{HandoffPeer, ScanMaterial},
};
use fleet_identity_protocol::EnrollmentId;
use std::fmt::Write as _;
use zeroize::Zeroizing;

const ALGORITHM: &[u8] = b"ML-KEM-768+ML-DSA-65+HKDF-SHA512+AES-256-GCM-v2";

pub struct NativeHandoffPeer {
    identity: PqdsaKeyPair,
    kid: MachineKeyIdWire,
}

fn random_bytes<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0; N];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| "fixture randomness unavailable")?;
    Ok(bytes)
}

fn transcript(domain: &[u8], fields: &[&[u8]]) -> Result<Vec<u8>> {
    let mut bytes = domain.to_vec();
    bytes.push(2);
    for field in fields {
        bytes.extend_from_slice(&u32::try_from(field.len())?.to_be_bytes());
        bytes.extend_from_slice(field);
    }
    Ok(bytes)
}

impl NativeHandoffPeer {
    pub fn generate() -> Result<Self> {
        let seed = Zeroizing::new(random_bytes::<32>()?);
        let identity = PqdsaKeyPair::from_seed(&ML_DSA_65_SIGNING, seed.as_ref())
            .map_err(|_| "fixture signing key")?;
        let hash = digest(&SHA512, identity.public_key().as_ref());
        let mut kid = String::from("mldsa65-sha512-");
        for byte in hash.as_ref().iter().take(16) {
            write!(kid, "{byte:02x}")?;
        }
        Ok(Self {
            identity,
            kid: kid.try_into()?,
        })
    }

    fn sign(&self, message: &[u8]) -> Result<MlDsaSignature> {
        let mut signature = [0; 3309];
        let len = self
            .identity
            .sign(message, &mut signature)
            .map_err(|_| "fixture signing failed")?;
        if len != signature.len() {
            return Err("unexpected ML-DSA-65 signature length".into());
        }
        Ok(STANDARD.encode(signature).try_into()?)
    }
}

impl HandoffPeer for NativeHandoffPeer {
    fn public_key(&self, enrollment: &EnrollmentId) -> Result<MachineHandoffPublicKeyWire> {
        Ok(MachineHandoffPublicKeyWire {
            enrollment_id: enrollment.clone(),
            kid: self.kid.clone(),
            ml_dsa_65_public_key_b64: STANDARD
                .encode(self.identity.public_key().as_ref())
                .try_into()?,
        })
    }

    fn sealed_challenge(
        &self,
        target: &HarnessMachineTarget,
        begin: &BeginMachineOnboarding,
    ) -> Result<(
        OnboardingChallengeWire,
        SealedHandoffEnvelopeWire,
        ScanMaterial,
    )> {
        if begin.harness != HarnessAccountKindWire::Codex
            || begin.method != OnboardingMethodWire::SetupToken
        {
            return Err("expected a Codex setup token challenge".into());
        }
        let private = DecapsulationKey::generate(&ML_KEM_768).map_err(|_| "fixture ML-KEM key")?;
        let public = private
            .encapsulation_key()
            .map_err(|_| "fixture encapsulation key")?;
        let ek = public.key_bytes().map_err(|_| "fixture public bytes")?;
        let id = begin.ceremony_id.as_str().as_bytes();
        let machine = target.machine_id.as_str().as_bytes();
        let expiry = begin.expires_at_ms.0.to_be_bytes();
        let mut fields = vec![
            ALGORITHM,
            id,
            machine,
            b"codex",
            self.kid.as_str().as_bytes(),
            b"setup_token",
            b"", // setupToken has a null authorizationUri.
            &expiry,
            ek.as_ref(),
        ];
        let signed = transcript(b"switchboard.onboarding.challenge.v2\0", &fields)?;
        let challenge = OnboardingChallengeWire::SealedMachineHandoff {
            ceremony_id: begin.ceremony_id.clone(),
            machine_id: target.machine_id.clone(),
            harness: begin.harness,
            kid: self.kid.clone(),
            method: begin.method,
            authorization_uri: None,
            expires_at_ms: begin.expires_at_ms,
            algorithm: HandoffAlgorithmWire::V2,
            ephemeral_ml_kem_768_ek_b64: STANDARD.encode(ek.as_ref()).try_into()?,
            ml_dsa_65_signature_b64: self.sign(&signed)?,
        };
        let (ciphertext, shared) = public
            .encapsulate()
            .map_err(|_| "fixture ML-KEM encapsulation")?;
        let kem = ciphertext.as_ref().to_vec();
        fields.push(&kem);
        let aad = transcript(b"switchboard.onboarding.envelope-aad.v2\0", &fields)?;
        let info = transcript(
            b"switchboard.onboarding.aead-key.v2\0",
            &[ALGORITHM, id, machine, b"codex", &kem],
        )?;
        let mut key = Zeroizing::new([0; 32]);
        hkdf::Salt::new(hkdf::HKDF_SHA512, digest(&SHA512, &signed).as_ref())
            .extract(shared.as_ref())
            .expand(&[&info], &AES_256_GCM)
            .and_then(|okm| okm.fill(key.as_mut()))
            .map_err(|_| "fixture key derivation")?;
        let nonce = random_bytes::<12>()?;
        let secret = format!(
            "synthetic / secret \"{}\"\n",
            STANDARD.encode(random_bytes::<48>()?)
        )
        .into_bytes();
        let mut aead = secret.clone();
        LessSafeKey::new(
            UnboundKey::new(&AES_256_GCM, key.as_ref()).map_err(|_| "fixture AEAD key")?,
        )
        .seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(aad.as_slice()),
            &mut aead,
        )
        .map_err(|_| "fixture sealing failed")?;
        let envelope = SealedHandoffEnvelopeWire {
            ceremony_id: begin.ceremony_id.clone(),
            algorithm: HandoffAlgorithmWire::V2,
            nonce_b64: STANDARD.encode(nonce).try_into()?,
            kem_ciphertext_b64: STANDARD.encode(&kem).try_into()?,
            aead_ciphertext_b64: STANDARD.encode(&aead).try_into()?,
        };
        Ok((challenge, envelope, ScanMaterial { secret, kem, aead }))
    }

    fn device_challenge(
        &self,
        target: &HarnessMachineTarget,
        begin: &BeginMachineOnboarding,
    ) -> Result<OnboardingChallengeWire> {
        if begin.harness != HarnessAccountKindWire::Codex
            || begin.method != OnboardingMethodWire::DeviceCode
        {
            return Err("expected a Codex device code challenge".into());
        }
        let uri = "https://example.invalid/activate";
        let code = STANDARD.encode(random_bytes::<9>()?);
        let signed = transcript(
            b"switchboard.onboarding.device-code.v2\0",
            &[
                begin.ceremony_id.as_str().as_bytes(),
                target.machine_id.as_str().as_bytes(),
                b"codex",
                self.kid.as_str().as_bytes(),
                uri.as_bytes(),
                code.as_bytes(),
                &begin.expires_at_ms.0.to_be_bytes(),
            ],
        )?;
        Ok(OnboardingChallengeWire::SignedDeviceCode {
            ceremony_id: begin.ceremony_id.clone(),
            machine_id: target.machine_id.clone(),
            harness: begin.harness,
            kid: self.kid.clone(),
            verification_uri: uri.into(),
            user_code: code.try_into()?,
            expires_at_ms: begin.expires_at_ms,
            ml_dsa_65_signature_b64: self.sign(&signed)?,
        })
    }
}
