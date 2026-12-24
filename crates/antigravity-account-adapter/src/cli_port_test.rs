use super::*;

#[test]
fn only_the_same_absolute_executable_can_be_bound_again() {
    let cli = NativeAntigravityCli::pending_provider_startup(
        crate::test_fixtures::manual_clock(),
        Duration::from_secs(1),
        vec![],
    );
    cli.bind_executable("/bin/agy".into()).unwrap();
    cli.bind_executable("/bin/agy".into()).unwrap();
    for path in ["agy", "/different/agy"] {
        assert!(matches!(
            cli.bind_executable(path.into()),
            Err(Error::CliUnavailable)
        ));
    }
}
