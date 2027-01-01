//! The call kinds a Mac can advertise on its own machine link.

use serde::{Deserialize, Deserializer, Serialize};
use std::collections::BTreeSet;

/// A Central-to-Mac call kind that a production Mac can advertise.
#[derive(
    Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum MacCallKind {
    ActivateApprovalLease,
    ClearApprovalLease,
    DeliverEnding,
    ApprovalNotice,
    StartScheduleRun,
    CreateSession,
    ControlSession,
    PromptSession,
    StagePromptPart,
    ReadPromptPart,
    DeliverRemotePromptOutcome,
    SessionAdmissionApproved,
    MachineChangeNotice,
}

/// A set serialized as an array. An empty set is a normal announcement.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(transparent)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct HandledMacCalls(BTreeSet<MacCallKind>);

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("duplicate supported Mac call kind: {call_kind:?}")]
pub struct DuplicateMacCallKind {
    pub call_kind: MacCallKind,
}

impl HandledMacCalls {
    /// An older Central rejects the entire announcement if any kind is unknown.
    #[must_use]
    pub fn for_central(&self, vocabulary: Option<crate::MacVocabulary>) -> Self {
        let mut announced = self.clone();
        if vocabulary.is_none_or(|v| v < crate::MacVocabulary::V6) {
            announced.0.remove(&MacCallKind::MachineChangeNotice);
        }
        if vocabulary.is_none_or(|v| v < crate::MacVocabulary::V7) {
            announced.0.remove(&MacCallKind::ActivateApprovalLease);
            announced.0.remove(&MacCallKind::ClearApprovalLease);
        }
        announced
    }

    #[must_use]
    pub fn contains(&self, call_kind: MacCallKind) -> bool {
        self.0.contains(&call_kind)
    }
}

impl TryFrom<Vec<MacCallKind>> for HandledMacCalls {
    type Error = DuplicateMacCallKind;

    fn try_from(call_kinds: Vec<MacCallKind>) -> Result<Self, Self::Error> {
        let mut handled_calls = BTreeSet::new();
        for call_kind in call_kinds {
            if !handled_calls.insert(call_kind) {
                return Err(DuplicateMacCallKind { call_kind });
            }
        }
        Ok(Self(handled_calls))
    }
}

impl<'de> Deserialize<'de> for HandledMacCalls {
    fn deserialize<Input: Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
        let call_kinds = Vec::<MacCallKind>::deserialize(input)?;
        Self::try_from(call_kinds).map_err(serde::de::Error::custom)
    }
}

/// The Mac announces its capabilities once after receiving Welcome.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct MacCapabilities {
    pub handled_calls: HandledMacCalls,
}

#[cfg(test)]
#[path = "mac_call_capabilities_test.rs"]
mod tests;

#[cfg(all(test, feature = "wire-export", not(target_arch = "wasm32")))]
#[path = "mac_call_capabilities_typescript_test.rs"]
mod typescript_tests;
