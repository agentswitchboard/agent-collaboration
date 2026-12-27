//! Validated MCP control-plane values: parsed where they enter (a wire request
//! or a stored row) so the rest of Central only ever holds well-formed ones.

use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// The most characters an attachment alias may hold.
pub const ATTACHMENT_ALIAS_MAX_CHARACTERS: usize = 32;
/// The most bytes an upstream tool name may hold.
pub const MCP_TOOL_NAME_MAX_BYTES: usize = 128;
/// The most bytes a connector endpoint URL may hold.
pub const CONNECTOR_URL_MAX_BYTES: usize = 2048;
/// The separator between an attachment alias and a tool name in `tools/list`.
pub const EXPOSED_TOOL_SEPARATOR: &str = "__";

/// Why a value was refused where it entered.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum InvalidMcpValue {
    #[error(
        "an attachment alias is 1 to 32 lowercase ASCII letters, digits or single underscores, starting with a letter"
    )]
    AttachmentAlias,
    #[error("a tool name is 1 to 128 bytes without control characters")]
    ToolName,
    #[error("a connector endpoint is an https URL of at most 2048 bytes without whitespace")]
    ConnectorUrl,
    #[error("a tool descriptor list names each tool once with a positive schema revision")]
    ToolDescriptors,
    #[error("a scope is 1 to 256 bytes without whitespace or control characters")]
    Scope,
    #[error("a pinned host is a lowercase DNS name of at most 253 bytes")]
    PinnedHost,
}

macro_rules! validated_text {
    ($(#[$attribute:meta])* $name:ident, $check:expr, $error:expr) => {
        $(#[$attribute])*
        #[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize, schemars::JsonSchema)]
        #[serde(try_from = "String", into = "String")]
        #[cfg_attr(
            all(feature = "wire-export", not(target_arch = "wasm32")),
            derive(specta::Type)
        )]
        pub struct $name(String);

        impl TryFrom<String> for $name {
            type Error = InvalidMcpValue;
            fn try_from(value: String) -> Result<Self, Self::Error> {
                let check: fn(&str) -> bool = $check;
                if check(&value) { Ok(Self(value)) } else { Err($error) }
            }
        }

        impl TryFrom<&str> for $name {
            type Error = InvalidMcpValue;
            fn try_from(value: &str) -> Result<Self, Self::Error> {
                Self::try_from(value.to_owned())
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

        impl std::fmt::Display for $name {
            fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str(&self.0)
            }
        }
    };
}

fn is_alias(value: &str) -> bool {
    let characters = value.chars().count();
    (1..=ATTACHMENT_ALIAS_MAX_CHARACTERS).contains(&characters)
        && value.starts_with(|character: char| character.is_ascii_lowercase())
        && value.chars().all(|character| {
            character.is_ascii_lowercase() || character.is_ascii_digit() || character == '_'
        })
        && !value.contains(EXPOSED_TOOL_SEPARATOR)
        && !value.ends_with('_')
}

fn is_tool_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MCP_TOOL_NAME_MAX_BYTES
        && !value.chars().any(char::is_control)
}

fn is_connector_url(value: &str) -> bool {
    value.len() <= CONNECTOR_URL_MAX_BYTES
        && value
            .strip_prefix("https://")
            .is_some_and(|rest| !rest.is_empty() && !rest.starts_with('/'))
        && !value
            .chars()
            .any(|character| character.is_whitespace() || character.is_control())
}

fn is_scope(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && !value
            .chars()
            .any(|character| character.is_whitespace() || character.is_control())
}

fn is_pinned_host(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 253
        && value.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label.chars().all(|character| {
                    character.is_ascii_lowercase() || character.is_ascii_digit() || character == '-'
                })
        })
}

validated_text!(
    /// A workspace-unique attachment name; tools appear as `<alias>__<tool>`.
    AttachmentAlias,
    is_alias,
    InvalidMcpValue::AttachmentAlias
);
validated_text!(
    /// One exact upstream MCP tool name (no wildcard grammar).
    McpToolName,
    is_tool_name,
    InvalidMcpValue::ToolName
);
validated_text!(
    /// A connector's https endpoint.
    ConnectorUrl,
    is_connector_url,
    InvalidMcpValue::ConnectorUrl
);
validated_text!(
    /// One OAuth scope a provider granted or a tool requires.
    McpScope,
    is_scope,
    InvalidMcpValue::Scope
);
validated_text!(
    /// One https host an account's credential may be sent to.
    PinnedHost,
    is_pinned_host,
    InvalidMcpValue::PinnedHost
);

impl AttachmentAlias {
    /// The name `tools/list` exposes for `tool` on this attachment.
    #[must_use]
    pub fn exposed_tool_name(&self, tool: &McpToolName) -> String {
        format!("{}{EXPOSED_TOOL_SEPARATOR}{}", self.0, tool.as_str())
    }
}

/// One reviewed upstream tool as the catalog records it. `schema_revision`
/// bumps only when this tool's schema or required scopes change.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct McpToolDescriptor {
    pub tool_name: McpToolName,
    pub schema_revision: u32,
    #[cfg_attr(
        all(feature = "wire-export", not(target_arch = "wasm32")),
        specta(type = specta_typescript::Unknown)
    )]
    pub input_schema: serde_json::Value,
    pub required_scopes: Vec<McpScope>,
}

/// A connector's tool snapshot: each tool once, each revision positive.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(try_from = "Vec<McpToolDescriptor>", into = "Vec<McpToolDescriptor>")]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct McpToolDescriptors(Vec<McpToolDescriptor>);

impl TryFrom<Vec<McpToolDescriptor>> for McpToolDescriptors {
    type Error = InvalidMcpValue;
    fn try_from(tools: Vec<McpToolDescriptor>) -> Result<Self, Self::Error> {
        let mut names = BTreeSet::new();
        for tool in &tools {
            if tool.schema_revision == 0 || !names.insert(tool.tool_name.clone()) {
                return Err(InvalidMcpValue::ToolDescriptors);
            }
        }
        Ok(Self(tools))
    }
}

impl From<McpToolDescriptors> for Vec<McpToolDescriptor> {
    fn from(tools: McpToolDescriptors) -> Self {
        tools.0
    }
}

impl McpToolDescriptors {
    #[must_use]
    pub fn tools(&self) -> &[McpToolDescriptor] {
        &self.0
    }

    /// The descriptor for exactly this tool name.
    #[must_use]
    pub fn find(&self, tool: &McpToolName) -> Option<&McpToolDescriptor> {
        self.0
            .iter()
            .find(|descriptor| &descriptor.tool_name == tool)
    }
}

#[cfg(test)]
#[path = "mcp_values_test.rs"]
mod tests;
