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
        fs2::FileExt::try_lock_exclusive(&file).unwrap();
        assert!(matches!(
            homes.authorize_default_home_mutation(true),
            Err(Error::HostLockHeld)
        ));
        drop(file);
        homes.authorize_default_home_mutation(true).unwrap();
        assert_eq!(fs::read(path).unwrap(), b"preserved");
    }
    assert!(!default.exists());
}

#[test]
fn nested_insecure_directories_are_refused_before_removal() {
    let (_guard, root) = super::fixture_root();
    let homes = CodexHomeManager::new(root.clone(), root.join("default"), vec![]);
    let account = profile(1);
    let dir = homes
        .prepare_profile_home(&account)
        .unwrap()
        .root_dir
        .join("nested");
    fs::create_dir(&dir).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(matches!(
        homes.remove_profile_home(&account),
        Err(Error::InvalidProfileDirectory { .. })
    ));
    assert!(dir.exists());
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
