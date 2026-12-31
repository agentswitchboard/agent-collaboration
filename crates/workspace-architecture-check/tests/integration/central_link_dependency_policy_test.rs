use super::{CargoMetadata, DependencyKind, check, check_shipped_closure};
use serde_json::{Value, json};

fn fixture(
    owner: &str,
    declared: Value,
    target: &str,
    resolved_kind: Option<DependencyKind>,
) -> CargoMetadata {
    let kind = resolved_kind.map(|kind| match kind {
        DependencyKind::Normal => "normal",
        DependencyKind::Build => "build",
        DependencyKind::Dev => "dev",
    });
    let to = |name: &str| format!("path+file:///model/{name}#0.1.158");
    let target_id = to(target);
    let owner_id = to(owner);
    let mut packages = vec![json!({
        "id":owner_id,"name":owner,"manifest_path":format!("/model/{owner}/Cargo.toml"),
        "source":null,"dependencies":declared
    })];
    let mut workspace_members = vec![owner_id.clone()];
    let mut nodes = vec![json!({
        "id":owner_id,
        "deps":kind.map_or_else(Vec::new, |kind| vec![json!({"pkg":target_id,"dep_kinds":[{"kind":kind}]})]),
    })];
    if owner != target {
        packages.push(json!({
            "id":target_id,"name":target,"manifest_path":format!("/model/{target}/Cargo.toml"),
            "source":null,"dependencies":[]
        }));
        workspace_members.push(target_id.clone());
        nodes.push(json!({"id":target_id,"deps":[]}));
    }
    serde_json::from_value(json!({"packages":packages,"workspace_members":workspace_members,"resolve":{"nodes":nodes}})).unwrap()
}

fn declared(name: &str, kind: Option<&str>, features: &[&str]) -> Value {
    json!([{
        "name":name,"kind":kind,"path":format!("/model/{name}"),"source":null,
        "features":features,"uses_default_features":true,
    }])
}

#[test]
fn only_the_driver_and_holder_can_take_a_production_run_gate_edge() {
    let metadata = fixture(
        "switchboard-message-system",
        declared("switchboard-run-gate", None, &[]),
        "switchboard-run-gate",
        Some(DependencyKind::Normal),
    );
    let error = check(&metadata).unwrap_err().to_string();
    assert_eq!(
        error,
        "BD1: forbidden Normal dependency switchboard-message-system -> switchboard-run-gate"
    );
}

#[test]
fn link_declared_features_do_not_enable_the_protocol_test_vocabulary() {
    let metadata = fixture(
        "switchboard-central-link",
        declared("central-link-protocol", None, &["test-support"]),
        "central-link-protocol",
        None,
    );
    let error = check(&metadata).unwrap_err().to_string();
    assert!(
        error.contains("forbidden link declared features"),
        "{error}"
    );
}

#[test]
fn link_declared_and_resolved_edges_reject_a_harness_dependency() {
    let metadata = fixture(
        "central-link-client",
        declared("acp-client-runtime", Some("build"), &[]),
        "acp-client-runtime",
        None,
    );
    let error = check(&metadata).unwrap_err().to_string();
    assert!(
        error.contains("forbidden link declared Build dependency"),
        "{error}"
    );
    let metadata = fixture(
        "switchboard-central-link",
        json!([]),
        "acp-client-runtime",
        Some(DependencyKind::Normal),
    );
    let error = check(&metadata).unwrap_err().to_string();
    assert!(
        error.contains("forbidden link resolved Normal dependency"),
        "{error}"
    );
}

#[test]
fn host_cannot_enable_the_loopback_test_constructor() {
    let metadata = fixture(
        "codex-router-host",
        declared("switchboard-central-link", None, &["test-support"]),
        "switchboard-central-link",
        None,
    );
    let error = check(&metadata).unwrap_err().to_string();
    assert!(
        error.contains("forbidden link declared Normal dependency codex-router-host -> switchboard-central-link"),
        "{error}"
    );
}

#[test]
fn host_registration_fixture_store_is_a_dev_only_edge() {
    let store = "switchboard-machine-enrollment-store";
    let fixture_metadata = fixture(
        "codex-router-host",
        declared(store, Some("dev"), &["test-support"]),
        store,
        Some(DependencyKind::Dev),
    );
    assert!(check(&fixture_metadata).is_ok());
    let shipping_metadata = fixture(
        "codex-router-host",
        declared(store, None, &["test-support"]),
        store,
        Some(DependencyKind::Normal),
    );
    assert_eq!(
        check(&shipping_metadata).unwrap_err().to_string(),
        "BD1: forbidden link declared Normal dependency codex-router-host -> switchboard-machine-enrollment-store"
    );
}

#[test]
fn central_server_is_rejected_on_a_shipped_path_and_allowed_in_the_fixture_dev_graph() {
    let metadata = fixture(
        "switchboard-central-link",
        json!([]),
        "collaboration-central-tokio",
        Some(DependencyKind::Normal),
    );
    let root = metadata.packages.first().unwrap();
    let error = check_shipped_closure(&metadata, root)
        .unwrap_err()
        .to_string();
    assert!(error.contains("reaches Central server package"), "{error}");
    let metadata = fixture(
        "switchboard-central-link-test",
        declared(
            "collaboration-central-tokio",
            Some("dev"),
            &["test-support"],
        ),
        "collaboration-central-tokio",
        Some(DependencyKind::Dev),
    );
    assert!(check(&metadata).is_ok());
}

#[test]
fn driver_closure_rejects_each_forbidden_transport() {
    for transport in ["reqwest-websocket", "native-tls", "openssl", "openssl-sys"] {
        let metadata = fixture(
            "switchboard-central-link",
            json!([]),
            transport,
            Some(DependencyKind::Normal),
        );
        let root = metadata.packages.first().unwrap();
        let error = check_shipped_closure(&metadata, root)
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("reaches forbidden transport") && error.contains(transport),
            "{error}"
        );
    }
}

#[test]
fn driver_closure_rejects_two_resolved_tungstenite_packages() {
    let mut metadata = fixture(
        "switchboard-central-link",
        json!([]),
        "tungstenite",
        Some(DependencyKind::Normal),
    );
    let other = "registry+https://github.com/rust-lang/crates.io-index#tungstenite@0.27.0";
    metadata.packages.push(serde_json::from_value(json!({"id":other, "name":"tungstenite", "manifest_path":"/alternate/Cargo.toml", "source":super::CRATES_IO})).unwrap());
    metadata.resolve.nodes.first_mut().unwrap().deps.push(
        serde_json::from_value(json!({"pkg":other,"dep_kinds":[{"kind":"normal"}]})).unwrap(),
    );
    metadata
        .resolve
        .nodes
        .push(serde_json::from_value(json!({"id":other,"deps":[]})).unwrap());
    let root = metadata.packages.first().unwrap();
    let error = check_shipped_closure(&metadata, root)
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("resolves multiple tungstenite versions"),
        "{error}"
    );
}

#[test]
fn driver_transport_edges_require_the_approved_source_identity() {
    let mut metadata = fixture(
        "switchboard-central-link",
        json!([]),
        "tokio-tungstenite",
        Some(DependencyKind::Normal),
    );
    let package = metadata
        .packages
        .iter_mut()
        .find(|package| package.name == "tokio-tungstenite")
        .unwrap();
    package.source = Some(super::CRATES_IO.to_owned());
    assert!(check(&metadata).is_ok());
    let package = metadata
        .packages
        .iter_mut()
        .find(|package| package.name == "tokio-tungstenite")
        .unwrap();
    package.source = Some("git+https://invalid.example/tokio-tungstenite".to_owned());
    let error = check(&metadata).unwrap_err().to_string();
    assert!(
        error.contains("forbidden link resolved Normal dependency"),
        "{error}"
    );
    let metadata = fixture(
        "switchboard-central-link",
        declared(
            "tokio-tungstenite",
            None,
            &["connect", "rustls-tls-webpki-roots"],
        ),
        "tokio-tungstenite",
        None,
    );
    let error = check(&metadata).unwrap_err().to_string();
    assert!(
        error.contains("forbidden link declared Normal dependency"),
        "{error}"
    );
}

#[test]
fn lease_adapter_declares_its_approved_edge_and_the_network_fixture_keeps_keychain_test_only() {
    let metadata = fixture(
        "switchboard-link-lease",
        declared("switchboard-machine-enrollment", None, &[]),
        "switchboard-machine-enrollment",
        Some(DependencyKind::Normal),
    );
    assert!(check(&metadata).is_ok());
    let forbidden = fixture(
        "switchboard-link-lease",
        declared("switchboard-machine-enrollment-store", None, &[]),
        "switchboard-machine-enrollment-store",
        Some(DependencyKind::Normal),
    );
    assert!(check(&forbidden).is_err());
    let forbidden_fixture = fixture(
        "codex-router-host",
        declared(
            "switchboard-machine-enrollment-store",
            None,
            &["test-support"],
        ),
        "switchboard-machine-enrollment-store",
        Some(DependencyKind::Normal),
    );
    assert!(check(&forbidden_fixture).is_err());
    let approved = fixture(
        "switchboard-central-link-test",
        declared(
            "switchboard-machine-enrollment-store",
            Some("dev"),
            &["test-support"],
        ),
        "switchboard-machine-enrollment-store",
        Some(DependencyKind::Dev),
    );
    assert!(check(&approved).is_ok());
}

#[test]
fn the_network_fixture_takes_the_loopback_sign_in_client_only_as_a_dev_edge() {
    let enrollment = "switchboard-machine-enrollment";
    let approved = fixture(
        "switchboard-central-link-test",
        declared(enrollment, Some("dev"), &["test-support"]),
        enrollment,
        Some(DependencyKind::Dev),
    );
    assert!(check(&approved).is_ok());
    let without_client = fixture(
        "switchboard-central-link-test",
        declared(enrollment, Some("dev"), &[]),
        enrollment,
        Some(DependencyKind::Dev),
    );
    assert_eq!(
        check(&without_client).unwrap_err().to_string(),
        "BD1: forbidden link declared features switchboard-central-link-test -> switchboard-machine-enrollment"
    );
    let shipping = fixture(
        "switchboard-central-link-test",
        declared(enrollment, None, &["test-support"]),
        enrollment,
        Some(DependencyKind::Normal),
    );
    assert_eq!(
        check(&shipping).unwrap_err().to_string(),
        "BD1: forbidden link declared Normal dependency switchboard-central-link-test -> switchboard-machine-enrollment"
    );
}

#[test]
fn only_debug_hosts_can_opt_into_these_fixture_edges() {
    for target in [
        super::DRIVER,
        super::ENROLLMENT_STORE,
        super::MESSAGE_SYSTEM,
    ] {
        for owner in [super::DEBUG_HOSTS, "another-debug-host"] {
            let mut declaration = declared(target, None, &["test-support"]);
            declaration[0]["optional"] = json!(true);
            let mut metadata = fixture(owner, declaration, target, None);
            assert!(check(&metadata).is_err());
            let activation = vec![format!("dep:{target}")];
            metadata.packages[0]
                .package_features
                .insert(super::LOCAL_CENTRAL.into(), activation.clone());
            assert_eq!(check(&metadata).is_ok(), owner == super::DEBUG_HOSTS);
            metadata.packages[0]
                .package_features
                .insert(super::PREVIEW_HOST.into(), activation.clone());
            assert_eq!(check(&metadata).is_ok(), owner == super::DEBUG_HOSTS);
            for route in [
                super::LOCAL_CENTRAL.to_owned(),
                super::PREVIEW_HOST.to_owned(),
                target.to_owned(),
                format!("{target}/test-support"),
                format!("{target}?/test-support"),
            ] {
                metadata.packages[0]
                    .package_features
                    .insert("alias".into(), vec![route]);
                assert!(check(&metadata).is_err());
                metadata.packages[0].package_features.remove("alias");
            }
            for feature in ["default", "signin-test-support", "runtime-test-support"] {
                metadata.packages[0]
                    .package_features
                    .insert(feature.into(), activation.clone());
                assert!(check(&metadata).is_err());
                metadata.packages[0].package_features.remove(feature);
            }
        }
    }
}
#[test]
fn link_diagnostics_cannot_enable_a_subscriber_or_unapproved_tracing_features() {
    for owner in [super::DRIVER, super::LEASE] {
        for (name, features, expected) in [
            (
                "tracing-subscriber",
                vec![],
                "forbidden link declared Normal dependency",
            ),
            ("tracing", vec!["log"], "forbidden link declared features"),
        ] {
            let declaration = json!([{"name":name,"kind":null,"path":null,"source":super::CRATES_IO,
                "features":features,"uses_default_features":true}]);
            let metadata = fixture(owner, declaration, name, None);
            let error = check(&metadata).unwrap_err().to_string();
            assert!(error.contains(expected), "{error}");
        }
    }
}
