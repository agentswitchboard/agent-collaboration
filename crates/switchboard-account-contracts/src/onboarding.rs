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
        ephemeral_pubkey_spki_b64: String,
        machine_key_signature_b64: String,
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
