//! Text that a producer may have cut to its limit, marked with the full size it had.

use std::{borrow::Cow, fmt};

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::decimal_count::DecimalCount;
use crate::object_reader::deserialize_object;

/// Text as reported, or the kept part of text the producer cut, with the full UTF-8 size.
///
/// A cut text always carries its full size, and the full size is never smaller than the
/// UTF-8 bytes kept. Whole text never carries a size.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BoundedText {
    text: String,
    full_bytes: Option<DecimalCount>,
}

/// The reason a bounded text was refused.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BoundedTextError {
    /// `cut` is true but no `fullBytes` was given.
    CutWithoutFullBytes,
    /// `cut` is false but `fullBytes` was given.
    WholeWithFullBytes,
    /// The full size is smaller than the UTF-8 bytes kept.
    FullBytesBelowKeptText { kept_bytes: u64, full_bytes: u64 },
}

impl fmt::Display for BoundedTextError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::CutWithoutFullBytes => {
                formatter.write_str("fullBytes is required when cut is true")
            }
            Self::WholeWithFullBytes => {
                formatter.write_str("fullBytes is allowed only when cut is true")
            }
            Self::FullBytesBelowKeptText {
                kept_bytes,
                full_bytes,
            } => write!(
                formatter,
                "fullBytes {full_bytes} is less than the {kept_bytes} UTF-8 bytes kept"
            ),
        }
    }
}

impl std::error::Error for BoundedTextError {}

impl BoundedText {
    /// Text that was not cut.
    #[must_use]
    pub fn whole(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            full_bytes: None,
        }
    }

    /// The kept part of a text that was cut, with the full text's UTF-8 size.
    pub fn cut(
        text: impl Into<String>,
        full_bytes: DecimalCount,
    ) -> Result<Self, BoundedTextError> {
        let text = text.into();
        let kept_bytes = u64::try_from(text.len()).unwrap_or(u64::MAX);
        if full_bytes.get() < kept_bytes {
            return Err(BoundedTextError::FullBytesBelowKeptText {
                kept_bytes,
                full_bytes: full_bytes.get(),
            });
        }
        Ok(Self {
            text,
            full_bytes: Some(full_bytes),
        })
    }

    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    #[must_use]
    pub const fn is_cut(&self) -> bool {
        self.full_bytes.is_some()
    }

    /// The full UTF-8 size of the text before it was cut; absent for whole text.
    #[must_use]
    pub const fn full_bytes(&self) -> Option<DecimalCount> {
        self.full_bytes
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OutgoingBoundedText<'text> {
    text: &'text str,
    cut: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    full_bytes: Option<DecimalCount>,
}

impl Serialize for BoundedText {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        OutgoingBoundedText {
            text: &self.text,
            cut: self.is_cut(),
            full_bytes: self.full_bytes,
        }
        .serialize(serializer)
    }
}

// An explicit null is refused like any other non-text size, so the reader and the
// schema agree that a whole text has no fullBytes key at all.
fn present_full_bytes<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<DecimalCount>, D::Error> {
    DecimalCount::deserialize(deserializer).map(Some)
}

impl<'de> Deserialize<'de> for BoundedText {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Wire {
            text: String,
            cut: bool,
            #[serde(default, deserialize_with = "present_full_bytes")]
            full_bytes: Option<DecimalCount>,
        }

        let Wire {
            text,
            cut,
            full_bytes,
        } = deserialize_object(deserializer)?;
        match (cut, full_bytes) {
            (false, None) => Ok(Self::whole(text)),
            (false, Some(_)) => Err(serde::de::Error::custom(
                BoundedTextError::WholeWithFullBytes,
            )),
            (true, None) => Err(serde::de::Error::custom(
                BoundedTextError::CutWithoutFullBytes,
            )),
            (true, Some(full_bytes)) => {
                Self::cut(text, full_bytes).map_err(serde::de::Error::custom)
            }
        }
    }
}

impl JsonSchema for BoundedText {
    fn schema_name() -> Cow<'static, str> {
        "BoundedText".into()
    }

    // JSON Schema cannot compare decimal text with a UTF-8 length, so the
    // fullBytes >= kept bytes rule is a declared plain-validator limitation.
    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        let full_bytes = generator.subschema_for::<DecimalCount>();
        json_schema!({
            "description": "Text as reported, or its kept part with the full UTF-8 size when the producer cut it.",
            "type": "object",
            "properties": {
                "text": {"type": "string"},
                "cut": {"type": "boolean"},
                "fullBytes": full_bytes,
            },
            "required": ["text", "cut"],
            "additionalProperties": false,
            "if": {"properties": {"cut": {"const": true}}},
            "then": {"required": ["fullBytes"]},
            "else": {"not": {"required": ["fullBytes"]}},
        })
    }
}
