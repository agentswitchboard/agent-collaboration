//! The model a keep-warm override or lookup names, carried on the wire only in
//! its normalized form: trimmed, ASCII lower-case, 1 to 128 characters, with no
//! whitespace or control character inside. Callers normalize what a person or a
//! harness wrote with [`KeepWarmModelWire::normalize`]; a frame carrying any
//! other text is refused. Central's `fleet_wakes::KeepWarmModelKey` applies the
//! same rule to what it stores.
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// The longest model key on the wire, in characters.
pub const KEEP_WARM_MODEL_MAX_CHARS: usize = 128;

/// A normalized model id.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct KeepWarmModelWire(String);

/// Why a model id cannot be named.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum KeepWarmModelWireRefusal {
    #[error("model is empty once trimmed")]
    Empty,
    #[error("model is longer than 128 characters")]
    TooLong,
    #[error("model contains whitespace or a control character")]
    InvalidCharacter,
    #[error("model is not in normalized (trimmed, lower-case) form")]
    NotNormalized,
}

impl KeepWarmModelWire {
    /// The normalized form of a model id as a person or a harness wrote it.
    pub fn normalize(raw: &str) -> Result<Self, KeepWarmModelWireRefusal> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(KeepWarmModelWireRefusal::Empty);
        }
        if trimmed.chars().count() > KEEP_WARM_MODEL_MAX_CHARS {
            return Err(KeepWarmModelWireRefusal::TooLong);
        }
        if trimmed
            .chars()
            .any(|character| character.is_whitespace() || character.is_control())
        {
            return Err(KeepWarmModelWireRefusal::InvalidCharacter);
        }
        Ok(Self(trimmed.to_ascii_lowercase()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::str::FromStr for KeepWarmModelWire {
    type Err = KeepWarmModelWireRefusal;

    /// Accepts only text already in normalized form.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let model = Self::normalize(text)?;
        if model.0 == text {
            Ok(model)
        } else {
            Err(KeepWarmModelWireRefusal::NotNormalized)
        }
    }
}

impl std::fmt::Display for KeepWarmModelWire {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl Serialize for KeepWarmModelWire {
    fn serialize<Output: Serializer>(&self, output: Output) -> Result<Output::Ok, Output::Error> {
        output.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for KeepWarmModelWire {
    fn deserialize<Input: Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
        let text = String::deserialize(input)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

impl schemars::JsonSchema for KeepWarmModelWire {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "KeepWarmModel".into()
    }

    fn json_schema(_generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "string",
            "minLength": 1,
            "maxLength": KEEP_WARM_MODEL_MAX_CHARS,
            "pattern": "^[^\\sA-Z]+$",
            "description": "Normalized model id: trimmed, lower-case, no whitespace."
        })
    }
}
