use super::*;
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
};

fn private_dir() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    dir
}
#[test]
fn trust_is_unprovisioned_or_verified_with_the_supplied_public_key() {
    let (mut raw, sig, key) = crate::cdhash_manifest::tests::signed_fixture();
    let dir = private_dir();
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

#[test]
fn manifest_and_signature_require_private_directories_and_bounded_regular_files() {
    let (raw, sig, key) = crate::cdhash_manifest::tests::signed_fixture();
    for (name, data) in [
        (TUI_CDHASH_MANIFEST_FILE, &raw),
        (TUI_CDHASH_MANIFEST_SIG_FILE, &sig),
    ] {
        let dir = private_dir();
        let load = |path: &std::path::Path| load_release_authenticator(path, Some(&key));
        let missing = || {
            assert!(matches!(
                load(dir.path()),
                Err(ReleaseTrustError::MissingManifest)
            ))
        };
        fs::write(dir.path().join(TUI_CDHASH_MANIFEST_FILE), &raw).unwrap();
        fs::write(dir.path().join(TUI_CDHASH_MANIFEST_SIG_FILE), &sig).unwrap();
        assert!(load(dir.path()).is_ok());

        let alias = dir.path().join("alias");
        symlink(dir.path(), &alias).unwrap();
        assert!(matches!(
            load(&alias),
            Err(ReleaseTrustError::MissingManifest)
        ));
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o755)).unwrap();
        missing();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();

        let path = dir.path().join(name);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o666)).unwrap();
        missing();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        fs::write(
            &path,
            vec![0; crate::cdhash_manifest::MAX_MANIFEST_FILE_BYTES + 1],
        )
        .unwrap();
        missing();
        let target = dir.path().join("real");
        fs::write(&target, data).unwrap();
        fs::remove_file(&path).unwrap();
        symlink(&target, &path).unwrap();
        missing();
        fs::remove_file(&path).unwrap();
        assert!(
            std::process::Command::new("mkfifo")
                .arg(&path)
                .status()
                .unwrap()
                .success()
        );
        missing();
    }
}

#[cfg(target_vendor = "apple")]
#[test]
fn manifest_accepts_the_apple_tmp_alias_but_rejects_a_nested_symlink() {
    let root = tempfile::tempdir_in("/tmp").unwrap();
    let parent = root.path().join("real");
    let directory = parent.join("broker");
    fs::create_dir_all(&directory).unwrap();
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
    let (raw, sig, key) = crate::cdhash_manifest::tests::signed_fixture();
    fs::write(directory.join(TUI_CDHASH_MANIFEST_FILE), raw).unwrap();
    fs::write(directory.join(TUI_CDHASH_MANIFEST_SIG_FILE), sig).unwrap();
    let alias = root.path().join("alias");
    symlink(&parent, &alias).unwrap();

    assert!(directory.starts_with("/tmp"));
    assert!(load_release_authenticator(&directory, Some(&key)).is_ok());
    assert!(matches!(
        load_release_authenticator(&alias.join("broker"), Some(&key)),
        Err(ReleaseTrustError::MissingManifest)
    ));
}

#[test]
fn shared_install_directory_accepts_the_exact_byte_limit_but_rejects_group_writes() {
    use crate::cdhash_manifest::MAX_MANIFEST_FILE_BYTES;
    let dir = private_dir();
    let file = dir.path().join(TUI_CDHASH_MANIFEST_FILE);
    let bytes = vec![42; MAX_MANIFEST_FILE_BYTES];
    fs::write(&file, &bytes).unwrap();
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o755)).unwrap();
    let access = ManifestDirAccess::SameUserOrRootNonWritableDir;
    let opened = access.open_directory(dir.path()).unwrap();
    assert_eq!(
        access
            .read_bounded_manifest_file(&opened, TUI_CDHASH_MANIFEST_FILE)
            .unwrap(),
        bytes
    );
    fs::set_permissions(&file, fs::Permissions::from_mode(0o664)).unwrap();
    assert!(
        access
            .read_bounded_manifest_file(&opened, TUI_CDHASH_MANIFEST_FILE)
            .is_err()
    );
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o775)).unwrap();
    assert!(access.open_directory(dir.path()).is_err());
}
