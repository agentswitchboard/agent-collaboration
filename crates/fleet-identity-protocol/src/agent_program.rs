//! Stable program identities. Name reservations belong to settings validation.
use crate::HarnessKind;
use icu_properties::{CodePointSetData, props::DefaultIgnorableCodePoint};
use serde::{Deserialize, Deserializer, Serialize, de::value::StrDeserializer};

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum InvalidCustomAgent {
    #[error(
        "id must be 1 to 32 lowercase ASCII letters, digits or hyphens and cannot start with a hyphen"
    )]
    Id,
    #[error("name must contain 1 to 64 visible characters with only ordinary interior spaces")]
    Name,
}

macro_rules! checked_text {
    ($name:ident) => {
        #[derive(
            Clone,
            Debug,
            Eq,
            PartialEq,
            Ord,
            PartialOrd,
            Hash,
            Serialize,
            Deserialize,
            schemars::JsonSchema,
        )]
        #[cfg_attr(
            all(feature = "wire-export", not(target_arch = "wasm32")),
            derive(specta::Type)
        )]
        #[serde(try_from = "String")]
        pub struct $name(String);

        impl $name {
            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl std::str::FromStr for $name {
            type Err = InvalidCustomAgent;
            fn from_str(value: &str) -> Result<Self, Self::Err> {
                Self::try_from(value.to_owned())
            }
        }
    };
}
checked_text!(CustomAgentId);
checked_text!(CustomAgentName);

impl TryFrom<String> for CustomAgentId {
    type Error = InvalidCustomAgent;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        if !(1..=32).contains(&value.len())
            || value.starts_with('-')
            || !value
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return Err(InvalidCustomAgent::Id);
        }
        Ok(Self(value))
    }
}

impl CustomAgentId {
    #[must_use]
    pub fn endpoint_id(&self) -> String {
        format!("acp-{}-local", self.0)
    }

    #[must_use]
    pub fn from_endpoint_id(endpoint: &str) -> Option<Self> {
        endpoint
            .strip_prefix("acp-")?
            .strip_suffix("-local")?
            .parse()
            .ok()
    }
}

impl TryFrom<String> for CustomAgentName {
    type Error = InvalidCustomAgent;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        let invisible = CodePointSetData::new::<DefaultIgnorableCodePoint>();
        if !(1..=64).contains(&value.chars().count())
            || value.trim() != value
            || value
                .chars()
                .any(|c| c.is_control() || (c.is_whitespace() && c != ' ') || invisible.contains(c))
        {
            return Err(InvalidCustomAgent::Name);
        }
        Ok(Self(value))
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum AgentProgram {
    Custom {
        id: CustomAgentId,
        name: CustomAgentName,
    },
    #[serde(untagged)]
    BuiltIn(HarnessKind),
}

#[derive(Debug, Clone, Copy, Eq, PartialEq, thiserror::Error)]
pub enum InvalidAgentProgram {
    #[error("unknown agent program")]
    Unknown,
    #[error("only a custom agent has an id and name and both are required")]
    Inconsistent,
    #[error(transparent)]
    InvalidCustom(#[from] InvalidCustomAgent),
}

impl AgentProgram {
    /// Rebuild a program from its discriminant and the two custom identity fields.
    pub fn from_parts(
        tag: &str,
        id: Option<&str>,
        name: Option<&str>,
    ) -> Result<Self, InvalidAgentProgram> {
        match (tag, id, name) {
            ("custom", Some(id), Some(name)) => Ok(Self::Custom {
                id: id.parse()?,
                name: name.parse()?,
            }),
            ("codex", None, None) => Ok(HarnessKind::Codex.into()),
            ("claude", None, None) => Ok(HarnessKind::Claude.into()),
            ("cursor", None, None) => Ok(HarnessKind::Cursor.into()),
            ("antigravity", None, None) => Ok(HarnessKind::Antigravity.into()),
            ("custom" | "codex" | "claude" | "cursor" | "antigravity", _, _) => {
                Err(InvalidAgentProgram::Inconsistent)
            }
            _ => Err(InvalidAgentProgram::Unknown),
        }
    }
}

impl From<HarnessKind> for AgentProgram {
    fn from(kind: HarnessKind) -> Self {
        Self::BuiltIn(kind)
    }
}

impl<'de> Deserialize<'de> for AgentProgram {
    fn deserialize<D: Deserializer<'de>>(decoder: D) -> Result<Self, D::Error> {
        // Serde's ordinary enum reader would also accept {"codex": null}.
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Wire {
            BuiltIn(String),
            Custom(CustomEnvelope),
        }
        named_wire_record! { pub struct CustomEnvelope as "CustomEnvelope" [deny_unknown_fields] { custom: NamedAgent } }
        named_wire_record! { pub struct NamedAgent as "NamedAgent" [deny_unknown_fields] { id: CustomAgentId, name: CustomAgentName } }

        match Wire::deserialize(decoder)? {
            Wire::BuiltIn(text) => {
                HarnessKind::deserialize(StrDeserializer::new(&text)).map(Self::BuiltIn)
            }
            Wire::Custom(CustomEnvelope {
                custom: NamedAgent { id, name },
            }) => Ok(Self::Custom { id, name }),
        }
    }
}

#[cfg(test)]
#[path = "agent_program_test.rs"]
mod tests;
