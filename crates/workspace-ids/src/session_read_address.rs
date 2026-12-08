//! The attachment generation and the three-part address every session read call names.
use std::borrow::Cow;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Serialize};

use crate::{MachineId, SessionId, SessionRef};

/// The largest integer every JSON consumer reads exactly (`2^53 - 1`).
const JSON_SAFE_INTEGER_MAX: u64 = 9_007_199_254_740_991;

// Central, the Router and TypeScript readers share this one type and its JSON-safe bound. The
// doc comment below is published in central's generated TypeScript; keep it unchanged.
/// Positive portable integer fencing a session's current physical attachment (starts at 1).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize)]
#[serde(transparent)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct AttachmentGeneration(
    // Rendered as a plain TypeScript `number` (a `f64` would render `number | null`); the
    // 2^53-1 bound lives in the reader and the JSON Schema.
    #[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), specta(type = u32))] u64,
);

/// The checked attachment generation constructors return this for a number outside `1..=2^53-1`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum AttachmentGenerationError {
    /// Generation zero is never issued; the first attachment is generation 1.
    #[error("attachmentGeneration must be a positive exact JSON integer (1..=2^53-1): zero")]
    Zero,
    /// A negative stored or supplied number.
    #[error("attachmentGeneration must be a positive exact JSON integer (1..=2^53-1): negative")]
    Negative,
    /// A number a JSON reader could round.
    #[error(
        "attachmentGeneration must be a positive exact JSON integer (1..=2^53-1): above 2^53-1"
    )]
    AboveJsonSafeMaximum,
}

impl AttachmentGeneration {
    pub const INITIAL: Self = Self(1);
    pub const MAX: u64 = JSON_SAFE_INTEGER_MAX;

    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }

    #[must_use]
    pub const fn as_i64(self) -> i64 {
        self.0.cast_signed()
    }

    #[must_use]
    pub const fn next(self) -> Option<Self> {
        if self.0 < Self::MAX {
            Some(Self(self.0 + 1))
        } else {
            None
        }
    }
}

impl TryFrom<u64> for AttachmentGeneration {
    type Error = AttachmentGenerationError;

    fn try_from(value: u64) -> Result<Self, Self::Error> {
        match value {
            0 => Err(AttachmentGenerationError::Zero),
            1..=JSON_SAFE_INTEGER_MAX => Ok(Self(value)),
            _ => Err(AttachmentGenerationError::AboveJsonSafeMaximum),
        }
    }
}

impl TryFrom<i64> for AttachmentGeneration {
    type Error = AttachmentGenerationError;

    fn try_from(value: i64) -> Result<Self, Self::Error> {
        u64::try_from(value)
            .map_err(|_| AttachmentGenerationError::Negative)
            .and_then(Self::try_from)
    }
}

impl From<AttachmentGeneration> for u64 {
    fn from(value: AttachmentGeneration) -> Self {
        value.0
    }
}

impl<'de> Deserialize<'de> for AttachmentGeneration {
    fn deserialize<Decoder: serde::Deserializer<'de>>(
        decoder: Decoder,
    ) -> Result<Self, Decoder::Error> {
        Self::try_from(u64::deserialize(decoder)?).map_err(serde::de::Error::custom)
    }
}

impl JsonSchema for AttachmentGeneration {
    fn schema_name() -> Cow<'static, str> {
        "AttachmentGeneration".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({"type":"integer","minimum":1,"maximum":9007199254740991_u64})
    }
}

/// The address every session read call names: the Router install holding the session, the
/// provider's session id, and the attachment generation the caller last saw.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct SessionReadAddress {
    pub machine_id: MachineId,
    pub session_id: SessionId,
    pub attachment_generation: AttachmentGeneration,
}

impl SessionReadAddress {
    /// The two-part session address without the attachment fence.
    #[must_use]
    pub fn session_ref(&self) -> SessionRef {
        SessionRef {
            machine_id: self.machine_id.clone(),
            session_id: self.session_id.clone(),
        }
    }
}

impl<'de> Deserialize<'de> for SessionReadAddress {
    fn deserialize<Decoder: serde::Deserializer<'de>>(
        decoder: Decoder,
    ) -> Result<Self, Decoder::Error> {
        struct ReadAddressReader;

        impl<'de> serde::de::Visitor<'de> for ReadAddressReader {
            type Value = SessionReadAddress;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a named session read address")
            }

            fn visit_map<Map: serde::de::MapAccess<'de>>(
                self,
                fields: Map,
            ) -> Result<Self::Value, Map::Error> {
                #[derive(Deserialize)]
                #[serde(
                    remote = "SessionReadAddress",
                    rename_all = "camelCase",
                    deny_unknown_fields
                )]
                struct AddressFields {
                    machine_id: MachineId,
                    session_id: SessionId,
                    attachment_generation: AttachmentGeneration,
                }

                AddressFields::deserialize(serde::de::value::MapAccessDeserializer::new(fields))
            }
        }

        decoder.deserialize_map(ReadAddressReader)
    }
}

#[cfg(test)]
#[path = "session_read_address_test.rs"]
mod tests;
