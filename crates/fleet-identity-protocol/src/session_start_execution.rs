//! Immutable execution facts shared by grant issue, preflight and registration.
use serde::{Deserialize, Serialize};

pub const CROSS_WORKSPACE_DELEGATE_MESSAGE: &str = "Delegates stay in the parent workspace. Starting a separate session in another workspace requires an approved start request, unavailable in this version.";

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
#[serde(rename_all = "camelCase")]
pub enum RemoteSessionAccess {
    WriteRestricted,
    WorkspaceWrite,
}

named_wire_record! {
    pub struct SessionStartExecution as "SessionStartExecution"
    [rename_all = "camelCase", deny_unknown_fields] {
        pub operation_id: StartOperationId,
        pub mode: StartMode,
        pub access: RemoteSessionAccess,
    }
}

macro_rules! start_text {
    ($name:ident) => {
        #[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
        #[cfg_attr(
            all(feature = "wire-export", not(target_arch = "wasm32")),
            derive(specta::Type)
        )]
        #[serde(try_from = "String", into = "String")]
        pub struct $name(String);

        impl TryFrom<String> for $name {
            type Error = &'static str;

            fn try_from(raw: String) -> Result<Self, Self::Error> {
                if raw.trim().is_empty() || raw.len() > 128 || raw.contains('\0') {
                    return Err(concat!(
                        stringify!($name),
                        " must contain 1 to 128 bytes without NUL"
                    ));
                }
                Ok(Self(raw))
            }
        }
        impl From<$name> for String {
            fn from(value: $name) -> Self {
                value.0
            }
        }
        impl $name {
            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }
    };
}
start_text!(StartOperationId);
start_text!(StartMode);

impl SessionStartExecution {
    pub fn new(
        operation_id: String,
        mode: String,
        access: RemoteSessionAccess,
    ) -> Result<Self, &'static str> {
        Ok(Self {
            operation_id: operation_id.try_into()?,
            mode: mode.try_into()?,
            access,
        })
    }
}
