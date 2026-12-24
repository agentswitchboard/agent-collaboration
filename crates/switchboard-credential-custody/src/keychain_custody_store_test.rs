use super::*;

#[test]
fn production_keychain_custody_is_refused_in_tests_before_touching_disk() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("harness-token-custody");
    assert!(matches!(
        open_platform_keychain_custody_for_production(&root, 1),
        Err(CustodyError::TestKeychainAccessForbidden)
    ));
    assert!(!root.exists());
}
