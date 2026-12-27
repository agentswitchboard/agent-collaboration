//! Offered approval options and their verified retention lifetimes.

use serde::{Deserialize, Serialize};

use crate::approval_values::{Label, OfferedOptionId};
use crate::approval_wire_codec::{approval_wire_record, approval_wire_union};
use crate::question_fields::{InvalidOfferedOptions, validate_options};

approval_wire_record! {
    [deny_unknown_fields]
    #[derive(Clone, Debug, Eq, PartialEq, schemars::JsonSchema)]
    #[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
    pub struct OfferedOption {
        pub id: OfferedOptionId,
        pub label: Label,
        pub effect: OptionEffect,
        pub lasts: OptionLifetime,
    }
}

impl OfferedOption {
    #[must_use]
    pub const fn admits_session_answer(&self) -> bool {
        match self.lasts {
            OptionLifetime::ThisRequest {}
            | OptionLifetime::ThisTurn { .. }
            | OptionLifetime::ThisSession { .. } => true,
            OptionLifetime::KeptUntilChanged { .. } | OptionLifetime::NotVerified {} => false,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum OptionEffect {
    Allow,
    Decline,
    Abort,
}

approval_wire_union! {
/// A verified lifetime determines which storage targets can be named.
/// A file cannot be declared as the storage for a turn-only option.
///
/// ```compile_fail,E0308
/// use approval_request_protocol::{OptionLifetime, RetainedOptionStorage};
/// let _ = OptionLifetime::ThisTurn { kept: RetainedOptionStorage::AgentRulesFile };
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq, schemars::JsonSchema)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum OptionLifetime {
    /// Only the current operation is authorized; no authorization is kept.
    ThisRequest {},
    ThisTurn {
        kept: TransientOptionStorage,
    },
    ThisSession {
        kept: TransientOptionStorage,
    },
    KeptUntilChanged {
        kept: RetainedOptionStorage,
    },
    /// The adapter cannot verify the duration or the destination.
    NotVerified {},
}
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum TransientOptionStorage {
    Nowhere,
    AgentMemory,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum RetainedOptionStorage {
    AgentSettingsFile,
    AgentRulesFile,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(try_from = "Vec<OfferedOption>", into = "Vec<OfferedOption>")]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct OfferedOptions(Vec<OfferedOption>);

impl OfferedOptions {
    pub fn new(options: Vec<OfferedOption>) -> Result<Self, InvalidOfferedOptions> {
        Self::try_from(options)
    }

    #[must_use]
    pub fn as_slice(&self) -> &[OfferedOption] {
        &self.0
    }
}

impl TryFrom<Vec<OfferedOption>> for OfferedOptions {
    type Error = InvalidOfferedOptions;

    fn try_from(options: Vec<OfferedOption>) -> Result<Self, Self::Error> {
        validate_options(options.len(), options.iter().map(|option| &option.id))?;
        Ok(Self(options))
    }
}

impl From<OfferedOptions> for Vec<OfferedOption> {
    fn from(options: OfferedOptions) -> Self {
        options.0
    }
}
