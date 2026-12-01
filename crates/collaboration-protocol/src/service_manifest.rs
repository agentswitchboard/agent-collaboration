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
    /// The selector for `endpoint`.
    #[must_use]
    pub const fn selector(&self, endpoint: McpEndpoint) -> &McpSelector {
        match endpoint {
            McpEndpoint::Session => &self.session,
            McpEndpoint::Coordination => &self.coordination,
            McpEndpoint::Workspace => &self.workspace,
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

impl<'de> Deserialize<'de> for ServiceManifest {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = serde_json::Value::deserialize(deserializer)?;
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
mod tests {
    use super::{SINGLE_ENDPOINT_MANIFEST_REFUSAL, ServiceManifest};
    use crate::McpEndpoint;
    use serde_json::json;

    fn endpoints() -> serde_json::Value {
        json!({
            "session":{"transport":"streamableHttp","url":"http://127.0.0.1:8788/mcp/session"},
            "coordination":{"transport":"streamableHttp","url":"http://127.0.0.1:8788/mcp/coordination"},
            "workspace":{"transport":"streamableHttp","url":"http://127.0.0.1:8788/mcp/workspace"}
        })
    }

    fn manifest(version: u8, router_proxy_endpoint: Option<&str>) -> serde_json::Value {
        let mut value = json!({
            "version":version,
            "serviceId":"00000000-0000-4000-8000-000000000001",
            "serviceEpoch":"00000000-0000-4000-8000-000000000002",
            "machineLabel":"test-machine",
            "serviceVersion":"0.1.40",
            "api":{"transport":"streamableHttpUnix","path":"control.sock"},
            "mcp":endpoints(),
            "nativeSchemaDigest":format!("sha256:{}", "b".repeat(64))
        });
        if let Some(endpoint) = router_proxy_endpoint {
            value["routerProxyEndpoint"] = json!(endpoint);
        }
        value
    }

    #[test]
    fn only_version_four_is_read_and_each_endpoint_has_its_own_url() {
        // Arrange
        let current = manifest(4, None);
        let others = [1, 2, 5].map(|version| manifest(version, None));

        // Act
        let read = serde_json::from_value::<ServiceManifest>(current).expect("version four");
        let refusals = others.map(|value| {
            serde_json::from_value::<ServiceManifest>(value)
                .expect_err("only version four is read")
                .to_string()
        });

        // Assert
        for endpoint in McpEndpoint::ALL {
            assert!(
                read.mcp.selector(endpoint).url.ends_with(endpoint.path()),
                "{endpoint:?}"
            );
        }
        for error in refusals {
            assert!(error.contains("unsupported manifest version"), "{error}");
        }
    }

    #[test]
    fn a_version_three_manifest_is_refused_with_the_restart_that_replaces_it() {
        // Arrange
        let mut version_three = manifest(3, None);
        version_three["mcp"] =
            json!({"transport":"streamableHttp","url":"http://127.0.0.1:8788/mcp"});

        // Act
        let error = serde_json::from_value::<ServiceManifest>(version_three)
            .expect_err("version three is refused")
            .to_string();

        // Assert
        assert!(error.contains(SINGLE_ENDPOINT_MANIFEST_REFUSAL), "{error}");
        assert!(error.contains("restart the Router"), "{error}");
    }

    #[test]
    fn a_version_three_raw_json_manifest_is_refused_regardless_of_key_order() {
        // Arrange
        let version_first = r#"{
            "version": 3,
            "serviceId": "00000000-0000-4000-8000-000000000001",
            "serviceEpoch": "00000000-0000-4000-8000-000000000002",
            "machineLabel": "test-machine",
            "serviceVersion": "0.1.40",
            "api": {"transport": "streamableHttpUnix", "path": "control.sock"},
            "mcp": {"transport": "streamableHttp", "url": "http://127.0.0.1:8788/mcp"}
        }"#;
        let mcp_before_version = r#"{
            "api": {"transport": "streamableHttpUnix", "path": "control.sock"},
            "mcp": {"transport": "streamableHttp", "url": "http://127.0.0.1:8788/mcp"},
            "serviceId": "00000000-0000-4000-8000-000000000001",
            "serviceEpoch": "00000000-0000-4000-8000-000000000002",
            "machineLabel": "test-machine",
            "serviceVersion": "0.1.40",
            "version": 3
        }"#;

        for raw in [version_first, mcp_before_version] {
            // Act
            let error = serde_json::from_str::<ServiceManifest>(raw)
                .expect_err("version three raw JSON is refused")
                .to_string();

            // Assert
            assert!(error.contains(SINGLE_ENDPOINT_MANIFEST_REFUSAL), "{error}");
            assert!(error.contains("restart the Router"), "{error}");
        }
    }

    #[test]
    fn a_single_mcp_selector_is_refused_by_its_shape_too() {
        // Arrange
        let mut single = manifest(4, None);
        single["mcp"] = json!({"transport":"streamableHttp","url":"http://127.0.0.1:8788/mcp"});

        // Act
        let parsed = serde_json::from_value::<ServiceManifest>(single);

        // Assert
        assert!(parsed.is_err());
    }

    #[test]
    fn non_object_missing_version_and_unknown_v4_fields_are_rejected() {
        // Arrange
        let mut missing_version = manifest(4, None);
        missing_version
            .as_object_mut()
            .expect("manifest object")
            .remove("version");
        let mut unknown_field = manifest(4, None);
        unknown_field["unexpectedField"] = json!("nope");

        // Act
        let non_object_error = serde_json::from_str::<ServiceManifest>("[]")
            .expect_err("non-object JSON must be rejected")
            .to_string();
        let missing_error = serde_json::from_value::<ServiceManifest>(missing_version)
            .expect_err("manifest without version must be rejected")
            .to_string();
        let unknown_error = serde_json::from_value::<ServiceManifest>(unknown_field)
            .expect_err("v4 manifest with unknown field must be rejected")
            .to_string();

        // Assert
        assert!(
            non_object_error.contains("expected a service manifest object"),
            "{non_object_error}"
        );
        assert!(
            missing_error.contains("missing field `version`"),
            "{missing_error}"
        );
        assert!(
            unknown_error.contains("unknown field `unexpectedField`"),
            "{unknown_error}"
        );
    }

    #[test]
    fn optional_fields_round_trip() {
        // Arrange
        let values = [manifest(4, Some("127.0.0.1:18787")), manifest(4, None), {
            let mut value = manifest(4, None);
            value
                .as_object_mut()
                .expect("manifest object")
                .remove("nativeSchemaDigest");
            value
        }];

        for value in values {
            // Act
            let parsed: ServiceManifest =
                serde_json::from_value(value.clone()).expect("version four manifest");

            // Assert
            assert_eq!(
                serde_json::to_value(parsed).expect("serialize manifest"),
                value
            );
        }
    }
}
