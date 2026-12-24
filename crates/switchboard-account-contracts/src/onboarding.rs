use crate::{AccountHarnessKind, CeremonyId};
use workspace_ids::MachineId;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnboardingMethod {
    DeviceCode,
    BrowserCodePaste,
    SetupToken,
    NativeApiKey,
}

/// Validate without changing the exact text signed by the machine.
pub fn valid_handoff_authorization_uri(method: OnboardingMethod, uri: Option<&str>) -> bool {
    match method {
        OnboardingMethod::DeviceCode => false,
        OnboardingMethod::SetupToken | OnboardingMethod::NativeApiKey => uri.is_none(),
        OnboardingMethod::BrowserCodePaste => uri.is_some_and(|raw| {
            (1..=4096).contains(&raw.len())
                && raw.bytes().all(|byte| byte.is_ascii_graphic())
                && raw.starts_with("https://")
                && url::Url::parse(raw).is_ok_and(|url| {
                    url.has_host()
                        && url.username().is_empty()
                        && url.password().is_none()
                        && url.fragment().is_none()
                })
        }),
    }
}

pub enum OnboardingChallenge {
    DeviceCode {
        verification_uri: String,
        user_code: zeroize::Zeroizing<String>,
        expires_at_ms: i64,
    },
    SealedMachineHandoff {
        ceremony_id: CeremonyId,
        machine_id: MachineId,
        harness: AccountHarnessKind,
        kid: String,
        ephemeral_ml_kem_768_ek_b64: String,
        ml_dsa_65_signature_b64: String,
        algorithm: String,
        method: OnboardingMethod,
        authorization_uri: Option<String>,
        expires_at_ms: i64,
    },
    LocalCliInstruction {
        command_hint: String,
    },
}

/// The machine signs the provider's device challenge before relaying it.
pub struct SignedDeviceCodeChallenge {
    pub ceremony_id: CeremonyId,
    pub machine_id: MachineId,
    pub harness: AccountHarnessKind,
    pub kid: String,
    pub verification_uri: String,
    pub user_code: zeroize::Zeroizing<String>,
    pub expires_at_ms: i64,
    pub ml_dsa_65_signature_b64: String,
}

pub struct SealedHandoffEnvelope {
    pub ceremony_id: CeremonyId,
    pub algorithm: String,
    pub kem_ciphertext_b64: String,
    pub nonce_b64: String,
    pub aead_ciphertext_b64: String,
}

#[cfg(test)]
#[path = "onboarding_test.rs"]
mod tests;
