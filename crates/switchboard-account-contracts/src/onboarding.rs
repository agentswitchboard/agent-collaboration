use crate::CeremonyId;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnboardingMethod {
    DeviceCode,
    BrowserCodePaste,
    SetupToken,
    NativeApiKey,
    CloudVaultLease,
}

pub enum OnboardingChallenge {
    DeviceCode {
        verification_uri: String,
        user_code: zeroize::Zeroizing<String>,
        expires_at_ms: i64,
    },
    SealedMachineHandoff {
        ceremony_id: CeremonyId,
        kid: String,
        ephemeral_ml_kem_768_ek_b64: String,
        ml_dsa_65_signature_b64: String,
        algorithm: String,
        method: OnboardingMethod,
        expires_at_ms: i64,
    },
    LocalCliInstruction {
        command_hint: String,
    },
    CloudVaultBind {
        vault_account_id: String,
    },
}

pub struct SealedHandoffEnvelope {
    pub ceremony_id: CeremonyId,
    pub algorithm: String,
    pub kem_ciphertext_b64: String,
    pub nonce_b64: String,
    pub aead_ciphertext_b64: String,
}
