//! Checked identities and facts persisted by the provider registration row.

use crate::SessionStoreError;
use chrono::{DateTime, SecondsFormat, Utc};
use collaboration_protocol::{
    AgentProgram, CustomAgentId, CustomAgentName, HarnessKind, ProviderKind,
};
use serde::{Deserialize, Serialize, de::Visitor};
use uuid::{Uuid, Variant};
use workspace_ids::CentralSessionId;

macro_rules! registration_ids {
    ($($name:ident),+ $(,)?) => {$ (
        #[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
        #[serde(try_from = "String", into = "String")]
        pub struct $name(String);

        impl TryFrom<String> for $name {
            type Error = SessionStoreError;

            fn try_from(value: String) -> Result<Self, Self::Error> {
                let parsed = Uuid::parse_str(&value).map_err(|_| SessionStoreError::InvalidRecord)?;
                if parsed.get_version_num() != 7 || parsed.get_variant() != Variant::RFC4122
                    || parsed.hyphenated().to_string() != value
                {
                    return Err(SessionStoreError::InvalidRecord);
                }
                Ok(Self(value))
            }
        }

        impl From<$name> for String {
            fn from(value: $name) -> Self { value.0 }
        }

        impl std::str::FromStr for $name {
            type Err = SessionStoreError;

            fn from_str(value: &str) -> Result<Self, Self::Err> { Self::try_from(value.to_owned()) }
        }

        impl $name {
            #[must_use]
            pub fn as_str(&self) -> &str { &self.0 }
        }
    )+ };
}

registration_ids!(RegistrationOrganizationId, RegistrationEnrollmentId);

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(from = "AgentProgram", into = "AgentProgram")]
pub enum StoredHarness {
    Codex,
    Claude,
    Cursor,
    Antigravity,
    Custom {
        id: CustomAgentId,
        name: CustomAgentName,
    },
}

impl From<AgentProgram> for StoredHarness {
    fn from(program: AgentProgram) -> Self {
        match program {
            AgentProgram::BuiltIn(HarnessKind::Codex) => Self::Codex,
            AgentProgram::BuiltIn(HarnessKind::Claude) => Self::Claude,
            AgentProgram::BuiltIn(HarnessKind::Cursor) => Self::Cursor,
            AgentProgram::BuiltIn(HarnessKind::Antigravity) => Self::Antigravity,
            AgentProgram::Custom { id, name } => Self::Custom { id, name },
        }
    }
}

impl From<StoredHarness> for AgentProgram {
    fn from(program: StoredHarness) -> Self {
        match program {
            StoredHarness::Codex => HarnessKind::Codex.into(),
            StoredHarness::Claude => HarnessKind::Claude.into(),
            StoredHarness::Cursor => HarnessKind::Cursor.into(),
            StoredHarness::Antigravity => HarnessKind::Antigravity.into(),
            StoredHarness::Custom { id, name } => Self::Custom { id, name },
        }
    }
}

/// The endpoints that can own a durable Router-managed session.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ManagedEndpoint {
    Provider(ProviderKind),
    CodexLocal,
    Custom(CustomAgentId),
}

impl ManagedEndpoint {
    #[must_use]
    pub fn parse(endpoint_id: &str) -> Option<Self> {
        if endpoint_id == "codex-local" {
            Some(Self::CodexLocal)
        } else {
            ProviderKind::from_canonical_endpoint_id(endpoint_id)
                .map(Self::Provider)
                .or_else(|| CustomAgentId::from_endpoint_id(endpoint_id).map(Self::Custom))
        }
    }

    #[must_use]
    pub fn as_str(&self) -> std::borrow::Cow<'static, str> {
        match self {
            Self::Provider(provider) => provider.canonical_endpoint_id().into(),
            Self::CodexLocal => "codex-local".into(),
            Self::Custom(id) => id.endpoint_id().into(),
        }
    }

    #[must_use]
    pub fn built_in_harness(&self) -> Option<StoredHarness> {
        match self {
            Self::Provider(ProviderKind::ClaudeCode) => Some(StoredHarness::Claude),
            Self::Provider(ProviderKind::Cursor) => Some(StoredHarness::Cursor),
            Self::Provider(ProviderKind::Antigravity) => Some(StoredHarness::Antigravity),
            Self::CodexLocal => Some(StoredHarness::Codex),
            Self::Custom(_) => None,
        }
    }

    #[must_use]
    pub fn matches_harness(&self, program: &StoredHarness) -> bool {
        match self {
            Self::Custom(expected) => {
                matches!(program, StoredHarness::Custom { id,.. } if expected==id)
            }
            Self::Provider(_) | Self::CodexLocal => {
                self.built_in_harness().as_ref() == Some(program)
            }
        }
    }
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
    type Error = SessionStoreError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        let parsed = value
            .parse::<DateTime<Utc>>()
            .map_err(|_| SessionStoreError::InvalidRecord)?;
        if value.len() == 24 && parsed.to_rfc3339_opts(SecondsFormat::Millis, true) == value {
            Ok(Self(value))
        } else {
            Err(SessionStoreError::InvalidRecord)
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
