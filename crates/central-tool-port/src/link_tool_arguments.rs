//! A Central-backed tool's arguments and the old inputs it refuses by name.
//!
//! It sits below both tool contracts, so the workspace and the coordination tools share one
//! removed-input rule.
use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::removed_field::RemovedField;

/// A tool's arguments, with the old inputs it refuses as removed rather than unknown.
pub trait LinkToolArguments: DeserializeOwned + JsonSchema {
    const REMOVED_INPUTS: &'static [(&'static str, RemovedField)];

    /// The removed input `value` carries, when it does not decode; by default, the first
    /// removed name it holds.
    fn removed_input(value: &Value) -> Option<RemovedField> {
        removed_input_by_name(Self::REMOVED_INPUTS, value)
    }
}

/// The first of `removed` that `value` names.
#[must_use]
pub fn removed_input_by_name(
    removed: &[(&str, RemovedField)],
    value: &Value,
) -> Option<RemovedField> {
    removed
        .iter()
        .find_map(|(name, field)| value.get(name).map(|_| *field))
}
