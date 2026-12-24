use serde_json::json;

use super::{
    ActiveFeatures, DRIVER, FeatureMetadata, FeaturePolicyError, LOOPBACK,
    check_declared_activation, check_fixture_activation, check_no_loopback,
};

fn feature_fixture(
    default_features: &[&str],
    forwards: &[&str],
    active: &[&str],
) -> FeatureMetadata {
    serde_json::from_value(json!({
        "packages": [
            {"id": "driver", "name": DRIVER, "features": {"default": default_features, "loopback-alias":[LOOPBACK], "test-support": []}, "dependencies": []},
            {"id": "host", "name": "codex-router-host", "features": {"default": ["nested"], "nested": forwards}, "dependencies": [
                {"name": DRIVER, "rename": "driver-alias", "kind": null, "features": [], "uses_default_features": true}
            ]}
        ],
        "workspace_members": ["driver", "host"],
        "resolve": {"nodes": [{"id": "driver", "features": active}, {"id": "host", "features": ["default", "nested"]}]}
    })).unwrap()
}

#[test]
fn loopback_cannot_be_activated_by_a_driver_default_alias() {
    let metadata = feature_fixture(
        &["loopback-alias"],
        &[],
        &["default", "loopback-alias", LOOPBACK],
    );
    assert!(
        matches!(check_declared_activation(&metadata), Err(FeaturePolicyError::DeclaredLoopback(package)) if package == DRIVER)
    );
}

#[test]
fn loopback_cannot_be_forwarded_through_a_renamed_dependency() {
    let metadata = feature_fixture(&[], &["driver-alias?/loopback-alias"], &[LOOPBACK]);
    assert!(
        matches!(check_declared_activation(&metadata), Err(FeaturePolicyError::DeclaredLoopback(package)) if package == "codex-router-host")
    );
}

#[test]
fn loopback_seen_in_a_selected_production_graph_is_refused() {
    let graph = ActiveFeatures::from([(DRIVER.to_owned(), [LOOPBACK.to_owned()].into())]);
    assert!(matches!(
        check_no_loopback(&graph, "codex-router-host"),
        Err(FeaturePolicyError::ShippedLoopback("codex-router-host"))
    ));
}

#[test]
fn real_central_fixture_is_allowed_and_must_have_loopback_enabled() {
    let metadata = feature_fixture(&[], &[], &[LOOPBACK]);
    let enabled = ActiveFeatures::from([(DRIVER.to_owned(), [LOOPBACK.to_owned()].into())]);
    assert!(check_declared_activation(&metadata).is_ok());
    assert!(check_fixture_activation(&metadata, &enabled).is_ok());
    assert!(matches!(
        check_fixture_activation(&metadata, &ActiveFeatures::new()),
        Err(FeaturePolicyError::FixtureWithoutLoopback)
    ));
    let inactive_metadata = feature_fixture(&[], &[], &[]);
    assert!(matches!(
        check_fixture_activation(&inactive_metadata, &enabled),
        Err(FeaturePolicyError::FixtureWithoutLoopback)
    ));
}

#[test]
fn debug_fixture_requires_private_optional_opt_in() {
    for name in [DRIVER, super::ENROLLMENT_STORE, super::MESSAGE_SYSTEM] {
        let mut metadata = feature_fixture(&[], &[], &[]);
        let owner = &mut metadata.packages[1];
        owner.name = super::DEBUG_HOSTS.to_owned();
        owner.publish = Some(vec![]);
        let dependency = &mut owner.dependencies[0];
        dependency.name = name.to_owned();
        dependency.optional = true;
        dependency.features = vec![LOOPBACK.to_owned()];
        owner.features.insert(
            super::super::LOCAL_CENTRAL.into(),
            vec!["dep:driver-alias".into()],
        );
        assert!(check_declared_activation(&metadata).is_ok());
        for route in [
            "dep:driver-alias",
            "driver-alias?/test-support",
            super::super::LOCAL_CENTRAL,
        ] {
            metadata.packages[1]
                .features
                .insert("nested".into(), vec![route.into()]);
            assert!(check_declared_activation(&metadata).is_err());
        }
        metadata.packages[1].features.remove("nested");
        metadata.packages[1].dependencies[0].optional = false;
        assert!(check_declared_activation(&metadata).is_err());
        metadata.packages[1].dependencies[0].optional = true;
        metadata.packages[1].publish = None;
        assert!(check_declared_activation(&metadata).is_err());
        let graph = ActiveFeatures::from([(name.into(), [LOOPBACK.into()].into())]);
        assert!(check_no_loopback(&graph, super::DEBUG_HOSTS).is_err());
    }
}
