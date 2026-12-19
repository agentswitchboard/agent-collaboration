use serde::{Deserialize, Serialize};

pub const PASSKEY_SECOND_FACTOR_METHOD: &str = "passkey";
pub const TICKET_KEY_LIFECYCLE_FRESH_PASSKEY_WINDOW_SECONDS: u32 = 60;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum SecondFactorMethod {
    Passkey,
    App,
    RecoveryCode,
    Other(String),
}

impl SecondFactorMethod {
    pub fn is_passkey(&self) -> bool {
        matches!(self, Self::Passkey)
    }

    pub(super) fn is_empty(&self) -> bool {
        matches!(self, Self::Other(value) if value.is_empty())
    }
}

impl TryFrom<String> for SecondFactorMethod {
    type Error = &'static str;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        match value.as_str() {
            "" => Err("empty second factor method"),
            PASSKEY_SECOND_FACTOR_METHOD => Ok(Self::Passkey),
            "app" => Ok(Self::App),
            "recoveryCode" => Ok(Self::RecoveryCode),
            _ => Ok(Self::Other(value)),
        }
    }
}

impl From<SecondFactorMethod> for String {
    fn from(value: SecondFactorMethod) -> Self {
        match value {
            SecondFactorMethod::Passkey => PASSKEY_SECOND_FACTOR_METHOD.to_owned(),
            SecondFactorMethod::App => "app".to_owned(),
            SecondFactorMethod::RecoveryCode => "recoveryCode".to_owned(),
            SecondFactorMethod::Other(value) => value,
        }
    }
}
