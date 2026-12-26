//! The published service manifest: how a client on this machine finds the collaboration API.
//!
//! Version 4 is the only version read. There is no connection handshake: a client takes the
//! Router's identity and version from here, then calls tools on the API socket it names, or on
//! the localhost URL of the MCP endpoint its configuration names.
use crate::{MachineLabel, McpEndpoint, NonEmptyText, SchemaDigest, UuidIdentity};
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;

/// The only manifest version a client reads.
pub const SERVICE_MANIFEST_VERSION: u8 = 4;

/// The version before three endpoints, refused with the step that replaces it.
const SINGLE_ENDPOINT_MANIFEST_VERSION: u8 = 3;

/// What a client is told when it finds a version 3 manifest.
pub const SINGLE_ENDPOINT_MANIFEST_REFUSAL: &str = "this is a version 3 service manifest, which names one MCP endpoint; restart the Router so it publishes the version 4 manifest";

/// MCP over HTTP on the owner-only Unix socket in the service directory.
#[derive(schemars::JsonSchema, Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ApiTransport {
    #[serde(rename = "streamableHttpUnix")]
    StreamableHttpUnix,
}

/// The API socket's file name inside the service directory.
#[derive(schemars::JsonSchema, Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ApiSocketPath {
    #[serde(rename = "control.sock")]
    ServiceSocket,
}

impl ApiSocketPath {
    #[must_use]
    pub const fn file_name(self) -> &'static str {
        match self {
            Self::ServiceSocket => "control.sock",
        }
    }
}

/// Where the CLIs reach the collaboration API.
#[derive(schemars::JsonSchema, Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApiSelector {
    pub transport: ApiTransport,
    pub path: ApiSocketPath,
}

#[derive(schemars::JsonSchema, Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum McpTransport {
    #[serde(rename = "streamableHttp")]
    StreamableHttp,
}

/// Where models reach one MCP endpoint over localhost TCP.
#[derive(schemars::JsonSchema, Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct McpSelector {
    pub transport: McpTransport,
    pub url: String,
}

/// Where models reach each of the API's three MCP endpoints over localhost TCP.
#[derive(schemars::JsonSchema, Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct McpEndpointSelectors {
    pub session: McpSelector,
    pub coordination: McpSelector,
    pub workspace: McpSelector,
}

impl McpEndpointSelectors {
    /// The selector for `endpoint`; none for the connectors, which the manifest does not name.
    #[must_use]
    pub const fn selector(&self, endpoint: McpEndpoint) -> Option<&McpSelector> {
        match endpoint {
            McpEndpoint::Session => Some(&self.session),
            McpEndpoint::Coordination => Some(&self.coordination),
            McpEndpoint::Workspace => Some(&self.workspace),
            McpEndpoint::Connectors => None,
        }
    }
}

#[derive(schemars::JsonSchema, Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ServiceManifest {
    #[schemars(range(min = 4, max = 4))]
    pub version: u8,
    pub service_id: UuidIdentity,
    pub service_epoch: UuidIdentity,
    pub machine_label: MachineLabel,
    /// The running Host's release version; clients warn when theirs differs.
    pub service_version: NonEmptyText,
    pub api: ApiSelector,
    pub mcp: McpEndpointSelectors,
    /// The Codex native schema bundle the Host published, when it started with one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_schema_digest: Option<SchemaDigest>,
    /// Router model-proxy listener used for Claude Code routed launches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub router_proxy_endpoint: Option<SocketAddr>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ServiceManifestV4 {
    #[serde(deserialize_with = "read_version")]
    version: u8,
    service_id: UuidIdentity,
    service_epoch: UuidIdentity,
    machine_label: MachineLabel,
    service_version: NonEmptyText,
    api: ApiSelector,
    mcp: McpEndpointSelectors,
    #[serde(default)]
    native_schema_digest: Option<SchemaDigest>,
    #[serde(default)]
    router_proxy_endpoint: Option<SocketAddr>,
}

/// A JSON value that refuses a repeated object key at any depth.
///
/// The manifest is buffered so `version` can be checked before the version 4 shape is decoded.
/// `serde_json::Value` keeps only the last of two equal keys, which would hide a duplicate field
/// the derived struct decoder refuses.
struct UniqueJsonValue(serde_json::Value);

impl<'de> Deserialize<'de> for UniqueJsonValue {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(UniqueJsonVisitor)
    }
}

struct UniqueJsonVisitor;

impl<'de> serde::de::Visitor<'de> for UniqueJsonVisitor {
    type Value = UniqueJsonValue;

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("a JSON value without repeated object keys")
    }

    fn visit_bool<E: serde::de::Error>(self, value: bool) -> Result<UniqueJsonValue, E> {
        Ok(UniqueJsonValue(serde_json::Value::Bool(value)))
    }

    fn visit_i64<E: serde::de::Error>(self, value: i64) -> Result<UniqueJsonValue, E> {
        Ok(UniqueJsonValue(serde_json::Value::Number(value.into())))
    }

    fn visit_u64<E: serde::de::Error>(self, value: u64) -> Result<UniqueJsonValue, E> {
        Ok(UniqueJsonValue(serde_json::Value::Number(value.into())))
    }

    fn visit_f64<E: serde::de::Error>(self, value: f64) -> Result<UniqueJsonValue, E> {
        Ok(UniqueJsonValue(
            serde_json::Number::from_f64(value).map_or(serde_json::Value::Null, Into::into),
        ))
    }

    fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<UniqueJsonValue, E> {
        Ok(UniqueJsonValue(serde_json::Value::String(value.to_owned())))
    }

    fn visit_string<E: serde::de::Error>(self, value: String) -> Result<UniqueJsonValue, E> {
        Ok(UniqueJsonValue(serde_json::Value::String(value)))
    }

    fn visit_unit<E: serde::de::Error>(self) -> Result<UniqueJsonValue, E> {
        Ok(UniqueJsonValue(serde_json::Value::Null))
    }

    fn visit_none<E: serde::de::Error>(self) -> Result<UniqueJsonValue, E> {
        Ok(UniqueJsonValue(serde_json::Value::Null))
    }

    fn visit_some<D: serde::Deserializer<'de>>(
        self,
        deserializer: D,
    ) -> Result<UniqueJsonValue, D::Error> {
        UniqueJsonValue::deserialize(deserializer)
    }

    fn visit_seq<A: serde::de::SeqAccess<'de>>(
        self,
        mut sequence: A,
    ) -> Result<UniqueJsonValue, A::Error> {
        let mut values = Vec::new();
        while let Some(UniqueJsonValue(value)) = sequence.next_element()? {
            values.push(value);
        }
        Ok(UniqueJsonValue(serde_json::Value::Array(values)))
    }

    fn visit_map<A: serde::de::MapAccess<'de>>(
        self,
        mut entries: A,
    ) -> Result<UniqueJsonValue, A::Error> {
        let mut object = serde_json::Map::new();
        while let Some(key) = entries.next_key::<String>()? {
            if object.contains_key(&key) {
                return Err(serde::de::Error::custom(format!("duplicate field `{key}`")));
            }
            let UniqueJsonValue(value) = entries.next_value()?;
            object.insert(key, value);
        }
        Ok(UniqueJsonValue(serde_json::Value::Object(object)))
    }
}

impl<'de> Deserialize<'de> for ServiceManifest {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let UniqueJsonValue(raw) = UniqueJsonValue::deserialize(deserializer)?;
        let Some(object) = raw.as_object() else {
            return Err(serde::de::Error::custom(
                "invalid type: expected a service manifest object",
            ));
        };
        if let Some(version_value) = object.get("version") {
            let version = u8::deserialize(version_value).map_err(serde::de::Error::custom)?;
            validate_version(version).map_err(serde::de::Error::custom)?;
        }
        let manifest = ServiceManifestV4::deserialize(raw).map_err(serde::de::Error::custom)?;
        Ok(Self {
            version: manifest.version,
            service_id: manifest.service_id,
            service_epoch: manifest.service_epoch,
            machine_label: manifest.machine_label,
            service_version: manifest.service_version,
            api: manifest.api,
            mcp: manifest.mcp,
            native_schema_digest: manifest.native_schema_digest,
            router_proxy_endpoint: manifest.router_proxy_endpoint,
        })
    }
}

fn validate_version(version: u8) -> Result<u8, &'static str> {
    if version == SINGLE_ENDPOINT_MANIFEST_VERSION {
        return Err(SINGLE_ENDPOINT_MANIFEST_REFUSAL);
    }
    if version != SERVICE_MANIFEST_VERSION {
        return Err("unsupported manifest version");
    }
    Ok(version)
}

fn read_version<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<u8, D::Error> {
    let version = u8::deserialize(deserializer)?;
    validate_version(version).map_err(serde::de::Error::custom)
}

#[cfg(test)]
#[path = "service_manifest_test.rs"]
mod tests;
