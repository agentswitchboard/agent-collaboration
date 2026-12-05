//! Checked identities and facts persisted by the provider registration row.

use crate::ProviderOperationStoreError;
use chrono::{DateTime, SecondsFormat, Utc};
use serde::{Deserialize, Serialize, de::Visitor};
use uuid::{Uuid, Variant};
use workspace_ids::CentralSessionId;

macro_rules! registration_ids {
    ($($name:ident),+ $(,)?) => {$ (
        #[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
        #[serde(try_from = "String", into = "String")]
        pub struct $name(String);

        impl TryFrom<String> for $name {
            type Error = ProviderOperationStoreError;

            fn try_from(value: String) -> Result<Self, Self::Error> {
                let parsed = Uuid::parse_str(&value).map_err(|_| ProviderOperationStoreError::InvalidRecord)?;
                if parsed.get_version_num() != 7 || parsed.get_variant() != Variant::RFC4122
                    || parsed.hyphenated().to_string() != value
                {
                    return Err(ProviderOperationStoreError::InvalidRecord);
                }
                Ok(Self(value))
            }
        }

        impl From<$name> for String {
            fn from(value: $name) -> Self { value.0 }
        }

        impl std::str::FromStr for $name {
            type Err = ProviderOperationStoreError;

            fn from_str(value: &str) -> Result<Self, Self::Err> { Self::try_from(value.to_owned()) }
        }

        impl $name {
            #[must_use]
            pub fn as_str(&self) -> &str { &self.0 }
        }
    )+ };
}

registration_ids!(RegistrationOrganizationId, RegistrationEnrollmentId);

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StoredHarness {
    Codex,
    Claude,
    Cursor,
    Antigravity,
}

struct NamedFacts<Decoder>(Decoder);

impl<'de, Decoder: serde::Deserializer<'de>> serde::Deserializer<'de> for NamedFacts<Decoder> {
    type Error = Decoder::Error;

    fn deserialize_any<Reader: Visitor<'de>>(
        self,
        visitor: Reader,
    ) -> Result<Reader::Value, Self::Error> {
        self.0.deserialize_map(visitor)
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 u8 u16 u32 u64 f32 f64 char str string bytes byte_buf option
        unit unit_struct newtype_struct seq tuple tuple_struct map struct enum identifier ignored_any
    }
}

// The stored tags use named maps so positional fields and unknown keys cannot
// be mistaken for facts about a persisted session.
macro_rules! stored_facts {
    ($name:ident, $remote:literal, $tag:literal, { $($variants:tt)* }) => {
        #[derive(Clone, Debug, Eq, PartialEq, Serialize)]
        #[serde(tag = $tag, rename_all = "camelCase", deny_unknown_fields)]
        pub enum $name { $($variants)* }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<Decoder: serde::Deserializer<'de>>(decoder: Decoder) -> Result<Self, Decoder::Error> {
                #[derive(Deserialize)]
                #[serde(remote = $remote, tag = $tag, rename_all = "camelCase", deny_unknown_fields)]
                enum Fields { $($variants)* }

                Fields::deserialize(NamedFacts(decoder))
            }
        }
    };
}

stored_facts!(StoredSessionKind, "StoredSessionKind", "kind", {
    Ordinary {},
    Delegate { parent: CentralSessionId },
});

stored_facts!(StoredSessionSettlement, "StoredSessionSettlement", "state", {
    Ended { cause: StoredEndCause, time: StoredSessionTime },
});

stored_facts!(StoredEndCause, "StoredEndCause", "kind", {
    EndedForGood {},
    GivenUp {},
    Revoked {},
    MachineRevoked {},
});

/// A Central settlement time saved in canonical UTC millisecond form.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct StoredSessionTime(String);

impl TryFrom<String> for StoredSessionTime {
    type Error = ProviderOperationStoreError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        let parsed = value
            .parse::<DateTime<Utc>>()
            .map_err(|_| ProviderOperationStoreError::InvalidRecord)?;
        if value.len() == 24 && parsed.to_rfc3339_opts(SecondsFormat::Millis, true) == value {
            Ok(Self(value))
        } else {
            Err(ProviderOperationStoreError::InvalidRecord)
        }
    }
}

impl From<StoredSessionTime> for String {
    fn from(value: StoredSessionTime) -> Self {
        value.0
    }
}

#[cfg(test)]
#[path = "provider_registration_facts_test.rs"]
mod tests;
