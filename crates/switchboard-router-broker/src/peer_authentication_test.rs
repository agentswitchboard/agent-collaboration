use super::*;
#[test]
fn trust_is_unprovisioned_or_verified_with_the_supplied_public_key() {
    let (mut raw, sig, key) = crate::cdhash_manifest::tests::signed_fixture();
    let dir = tempfile::tempdir().unwrap();
    let load = |key| load_release_authenticator(dir.path(), key);
    assert!(matches!(
        load(None),
        Err(ReleaseTrustError::UnprovisionedKey)
    ));
    assert!(matches!(
        load(Some(&key)),
        Err(ReleaseTrustError::MissingManifest)
    ));
    let path = dir.path().join(TUI_CDHASH_MANIFEST_FILE);
    std::fs::write(&path, &raw).unwrap();
    std::fs::write(dir.path().join(TUI_CDHASH_MANIFEST_SIG_FILE), sig).unwrap();
    assert!(load(Some(&key)).is_ok());
    raw.push(b' ');
    std::fs::write(path, raw).unwrap();
    assert!(matches!(
        load(Some(&key)),
        Err(ReleaseTrustError::InvalidManifest)
    ));
}
