use super::{
    Package, QUALIFIED, SDK, package_version, successful_output, supports_initialize_delivery,
};
#[test]
fn sdk_floor_requires_initialize_delivery() {
    for (version, supported) in [
        ("0.3.280", false),
        ("0.3.341-alpha", false),
        ("0.3.340", false),
        (QUALIFIED, true),
        ("0.4.0", true),
        ("unknown", false),
    ] {
        let p = Package {
            name: SDK.into(),
            version: version.into(),
        };
        assert_eq!(
            package_version(&p).is_some_and(|v| supports_initialize_delivery(&v)),
            supported,
            "{version}"
        );
    }
    assert!(
        package_version(&Package {
            name: "unrelated".into(),
            version: QUALIFIED.into()
        })
        .is_none()
    );
}
#[test]
fn failing_npm_root_does_not_expose_stdout_as_an_installation() {
    let npm = successful_output(false, b"/unused/node_modules\n");
    let pnpm = successful_output(true, b"/global/v11\n");
    assert!(npm.is_none());
    assert_eq!(
        [pnpm, npm].into_iter().flatten().collect::<Vec<_>>(),
        ["/global/v11"]
    );
}
