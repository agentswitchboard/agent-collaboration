use super::profile;
use codex_account_adapter::{CodexAdapterError as Error, CodexHomeManager};
use std::{
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt, symlink},
};
use switchboard_account_contracts::{AccountDirectoryLockPort, AdapterPortError, ProfileHomeKind};

#[tokio::test]
async fn managed_removal_respects_lock_and_preserves_sibling() {
    let (_guard, root) = super::fixture_root();
    let homes = CodexHomeManager::new(root.clone(), root.join("default"), vec![]);
    let first = profile(1);
    let spec = homes.prepare_profile_home(&first).unwrap();
    let sibling = homes.prepare_profile_home(&profile(2)).unwrap();
    assert_eq!(
        spec.root_dir,
        root.join("harness-profiles")
            .join(String::from(first.profile_id))
    );
    for dir in [&spec.root_dir, &root.join("s")] {
        assert_eq!(dir.metadata().unwrap().mode() & 0o7777, 0o700);
    }
    let guard = homes.lock_directory(&first).await.unwrap();
    assert!(matches!(
        homes.lock_directory(&first).await,
        Err(AdapterPortError::Unavailable)
    ));
    assert!(matches!(
        homes.remove_profile_home(&first),
        Err(Error::DirectoryLockBusy)
    ));
    drop(guard);
    let _listener = std::os::unix::net::UnixListener::bind(&spec.socket_path).unwrap();
    homes.remove_profile_home(&first).unwrap();
    assert!(!spec.root_dir.exists() && !spec.socket_path.exists());
    assert!(sibling.root_dir.exists());
}

#[test]
fn refuses_redirected_or_shared_profile_entries() {
    let (_guard, root) = super::fixture_root();
    let homes = CodexHomeManager::new(root.clone(), root.join("default"), vec![]);
    let account = profile(1);
    let dir = homes.prepare_profile_home(&account).unwrap().root_dir;
    let sentinel = root.join("external");
    fs::write(&sentinel, "unchanged").unwrap();
    let auth = dir.join("auth.json");
    for hard in [true, false] {
        if hard {
            fs::hard_link(&sentinel, &auth).unwrap()
        } else {
            symlink(&sentinel, &auth).unwrap()
        }
        assert!(matches!(
            homes.prepare_profile_home(&account),
            Err(Error::InvalidProfileDirectory { .. })
        ));
        assert!(homes.remove_profile_home(&account).is_err());
        fs::remove_file(&auth).unwrap();
    }
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(matches!(
        homes.prepare_profile_home(&account),
        Err(Error::InvalidProfileDirectory { .. })
    ));
    fs::remove_dir(&dir).unwrap();
    symlink(&root, &dir).unwrap();
    assert!(matches!(
        homes.prepare_profile_home(&account),
        Err(Error::InvalidProfileDirectory { .. })
    ));
    assert_eq!(fs::read(&sentinel).unwrap(), b"unchanged");
}

#[test]
fn default_home_is_read_only_and_both_host_locks_veto_mutation() {
    let (_guard, root) = super::fixture_root();
    let default = root.join("default");
    let legacy = root.join("legacy.lock");
    let homes = CodexHomeManager::new(root.clone(), default.clone(), vec![legacy.clone()]);
    let mut account = profile(1);
    account.home = ProfileHomeKind::DefaultHome;
    assert_eq!(
        homes.prepare_profile_home(&account).unwrap().root_dir,
        default
    );
    assert!(matches!(
        homes.remove_profile_home(&account),
        Err(Error::DefaultHomeRemovalForbidden)
    ));
    assert!(matches!(
        homes.authorize_default_home_mutation(false),
        Err(Error::DefaultHomeConfirmationRequired)
    ));
    for path in [root.join("host.lock"), legacy] {
        fs::write(&path, "preserved").unwrap();
        let file = fs::File::open(&path).unwrap();
        file.try_lock().unwrap();
        assert!(matches!(
            homes.authorize_default_home_mutation(true),
            Err(Error::HostLockHeld)
        ));
        drop(file);
        let reader = fs::File::open(&path).unwrap();
        reader.try_lock_shared().unwrap();
        homes.authorize_default_home_mutation(true).unwrap();
        drop(reader);
        homes.authorize_default_home_mutation(true).unwrap();
        assert_eq!(fs::read(path).unwrap(), b"preserved");
    }
    assert!(!default.exists());
}

#[test]
fn codex_owned_contents_allow_reopen_and_removal_without_following_links() {
    let (_guard, root) = super::fixture_root();
    let homes = CodexHomeManager::new(root.clone(), root.join("default"), vec![]);
    let account = profile(1);
    let spec = homes.prepare_profile_home(&account).unwrap();
    let sessions = spec.root_dir.join("sessions");
    fs::create_dir(&sessions).unwrap();
    fs::set_permissions(&sessions, fs::Permissions::from_mode(0o755)).unwrap();
    let packages = spec.root_dir.join("packages/standalone");
    fs::create_dir_all(&packages).unwrap();
    let sentinel = root.join("external");
    fs::write(&sentinel, b"preserved").unwrap();
    symlink(sentinel.canonicalize().unwrap(), packages.join("current")).unwrap();
    assert_eq!(homes.prepare_profile_home(&account).unwrap(), spec);
    homes.remove_profile_home(&account).unwrap();
    assert!(!spec.root_dir.exists());
    assert_eq!(fs::read(sentinel).unwrap(), b"preserved");
}

#[tokio::test]
async fn private_lock_is_single_link_even_for_default_home() {
    let (_dir, root) = super::fixture_root();
    let default = root.join("default");
    let homes = CodexHomeManager::new(root.clone(), default.clone(), vec![]);
    let mut account = profile(1);
    account.home = ProfileHomeKind::DefaultHome;
    drop(homes.lock_directory(&account).await.unwrap());
    let lock = fs::read_dir(root.join("locks"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert_eq!(lock.metadata().unwrap().mode() & 0o7777, 0o600);
    let other = root.join("second");
    fs::hard_link(&lock, &other).unwrap();
    assert!(homes.lock_directory(&account).await.is_err());
    fs::remove_file(&lock).unwrap();
    symlink("missing", &lock).unwrap();
    assert!(homes.lock_directory(&account).await.is_err());
    assert!(!default.exists());
}

#[test]
fn absolute_parent_alias_is_allowed_only_above_the_managed_chain() {
    let temp = tempfile::Builder::new()
        .prefix("sock-")
        .tempdir_in("/tmp")
        .unwrap();
    let parent = temp.path().join("real");
    fs::create_dir(&parent).unwrap();
    let alias = temp.path().join("alias");
    // A temporary root can itself use a macOS volume alias. Keep sibling links local.
    symlink(parent.file_name().unwrap(), &alias).unwrap();
    assert!(alias.is_dir());
    let root = alias.join("state");
    assert!(root.is_absolute());
    let homes = CodexHomeManager::new(root.clone(), alias.join("default"), vec![]);
    let account = profile(3);
    let spec = homes.prepare_profile_home(&account).unwrap();
    let auth = spec.root_dir.join("auth.json");
    fs::write(
        &auth,
        br#"{"auth_mode":"chatgpt","tokens":{"account_id":"fixture","access_token":"fixture"}}"#,
    )
    .unwrap();
    codex_account_adapter::read_auth_file_fingerprint(&auth).unwrap();
    fs::write(root.join("host.lock"), "unchanged").unwrap();
    homes.authorize_default_home_mutation(true).unwrap();

    for path in [
        root.clone(),
        root.join("harness-profiles"),
        spec.root_dir.clone(),
        auth.clone(),
        root.join("s"),
    ] {
        let saved = path.with_extension("saved");
        fs::rename(&path, &saved).unwrap();
        symlink(saved.file_name().unwrap(), &path).unwrap();
        assert!(path.exists(), "the redirected target must exist: {path:?}");
        assert!(homes.prepare_profile_home(&account).is_err(), "{path:?}");
        assert!(homes.remove_profile_home(&account).is_err(), "{path:?}");
        if path != root.join("s") {
            assert!(
                codex_account_adapter::read_auth_file_fingerprint(&auth).is_err(),
                "{path:?}"
            );
        }
        fs::remove_file(&path).unwrap();
        fs::rename(saved, &path).unwrap();
    }
    let traversal = alias.join("state/../state");
    let invalid = CodexHomeManager::new(traversal, alias.join("default"), vec![]);
    assert!(invalid.prepare_profile_home(&account).is_err());
    assert!(
        codex_account_adapter::read_auth_file_fingerprint(
            &spec
                .root_dir
                .join("../")
                .join(String::from(account.profile_id))
                .join("auth.json")
        )
        .is_err()
    );
    homes.remove_profile_home(&account).unwrap();
}

#[test]
fn host_probe_rejects_redirected_and_shared_lock_files() {
    let (_guard, root) = super::fixture_root();
    let homes = CodexHomeManager::new(root.clone(), root.join("default"), vec![]);
    let lock = root.join("host.lock");
    fs::write(root.join("other"), "another file").unwrap();
    symlink("other", &lock).unwrap();
    assert!(homes.authorize_default_home_mutation(true).is_err());
    fs::remove_file(&lock).unwrap();
    fs::hard_link(root.join("other"), &lock).unwrap();
    assert!(homes.authorize_default_home_mutation(true).is_err());
}

#[test]
fn managed_socket_is_never_replaced_by_a_regular_file_or_a_link() {
    let (_guard, root) = super::fixture_root();
    let homes = CodexHomeManager::new(root.clone(), root.join("default"), vec![]);
    let account = profile(1);
    let spec = homes.prepare_profile_home(&account).unwrap();
    let target = root.join("target.sock");
    let _listener = std::os::unix::net::UnixListener::bind(&target).unwrap();
    fs::write(&spec.socket_path, "preserved").unwrap();
    assert!(homes.prepare_profile_home(&account).is_err());
    assert!(homes.remove_profile_home(&account).is_err());
    assert_eq!(fs::read(&spec.socket_path).unwrap(), b"preserved");
    fs::remove_file(&spec.socket_path).unwrap();
    symlink(target.canonicalize().unwrap(), &spec.socket_path).unwrap();
    assert!(homes.prepare_profile_home(&account).is_err());
    assert!(homes.remove_profile_home(&account).is_err());
    assert!(target.exists());
}
