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

/// The raw text of a valid version 4 manifest with `field` repeated as the first member.
fn raw_with_leading_member(field: &str) -> String {
    let raw = serde_json::to_string(&manifest(4, None)).expect("serialize manifest");
    let members = raw.strip_prefix('{').expect("manifest text is an object");
    format!("{{{field},{members}")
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
    for endpoint in McpEndpoint::WITH_ROUTER_TOOLS {
        assert!(
            read.mcp
                .selector(endpoint)
                .unwrap()
                .url
                .ends_with(endpoint.path()),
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
    version_three["mcp"] = json!({"transport":"streamableHttp","url":"http://127.0.0.1:8788/mcp"});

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
fn raw_json_with_a_repeated_top_level_field_is_refused() {
    // Arrange
    let cases = [
        (
            "machineLabel",
            raw_with_leading_member(r#""machineLabel":"other-machine""#),
        ),
        ("version", raw_with_leading_member(r#""version":4"#)),
    ];

    for (field, raw) in cases {
        // Act
        let error = serde_json::from_str::<ServiceManifest>(&raw)
            .expect_err("a repeated top-level field is refused")
            .to_string();

        // Assert
        assert!(
            error.contains(&format!("duplicate field `{field}`")),
            "{field}: {error}"
        );
    }
}

#[test]
fn raw_json_with_a_repeated_field_inside_an_endpoint_selector_is_refused() {
    // Arrange
    let session_url = r#""url":"http://127.0.0.1:8788/mcp/session""#;
    let raw = serde_json::to_string(&manifest(4, None)).expect("serialize manifest");
    assert!(raw.contains(session_url), "{raw}");
    let repeated = raw.replacen(
        session_url,
        &format!(r#"{session_url},"url":"http://127.0.0.1:9999/mcp/session""#),
        1,
    );

    // Act
    let error = serde_json::from_str::<ServiceManifest>(&repeated)
        .expect_err("a repeated nested field is refused")
        .to_string();

    // Assert
    assert!(error.contains("duplicate field `url`"), "{error}");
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
