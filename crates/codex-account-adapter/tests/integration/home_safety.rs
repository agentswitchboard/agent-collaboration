use super::profile;
use codex_account_adapter::{CodexAdapterError as Error, CodexHomeManager};
use std::{
    fs,
    os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt, symlink},
};
use switchboard_account_contracts::{AccountDirectoryLockPort, AdapterPortError};

#[tokio::test]
async fn managed_removal_respects_lock_and_preserves_sibling() {
    let (_guard, root) = super::fixture_root();
    let homes = CodexHomeManager::new(root.clone(), root.join("default"));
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
    let (locked, guard) = homes.prepare_locked_profile_home(&first).unwrap();
    assert_eq!(locked, spec);
    assert!(matches!(
        homes.sync_profile(&first),
        Err(Error::DirectoryLockBusy)
    ));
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
    let homes = CodexHomeManager::new(root.clone(), root.join("default"));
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
    fs::remove_dir(dir.join("plugins/cache")).unwrap();
    fs::remove_dir(dir.join("plugins")).unwrap();
    fs::remove_dir(dir.join("skills")).unwrap();
    fs::remove_dir_all(dir.join("rules")).unwrap();
    fs::remove_file(dir.join("config.toml")).unwrap();
    fs::remove_file(dir.join("profile.lock")).unwrap();
    fs::remove_dir(&dir).unwrap();
    symlink(&root, &dir).unwrap();
    assert!(matches!(
        homes.prepare_profile_home(&account),
        Err(Error::InvalidProfileDirectory { .. })
    ));
    assert_eq!(fs::read(&sentinel).unwrap(), b"unchanged");
}

#[test]
fn managed_paths_cannot_overlap_user_home() {
    let (_guard, root) = super::fixture_root();
    let default = root.join("default");
    let homes = CodexHomeManager::new(default.join("state"), default.clone());
    assert!(homes.prepare_profile_home(&profile(1)).is_err());
    assert!(!default.exists());
    let homes = CodexHomeManager::new(root.clone(), root.join("harness-profiles"));
    assert!(homes.prepare_profile_home(&profile(1)).is_err());
}

#[test]
fn codex_owned_contents_allow_reopen_and_removal_without_following_links() {
    let (_guard, root) = super::fixture_root();
    let homes = CodexHomeManager::new(root.clone(), root.join("default"));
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
async fn private_lock_is_single_link() {
    let (_dir, root) = super::fixture_root();
    let default = root.join("default");
    let homes = CodexHomeManager::new(root.clone(), default.clone());
    let account = profile(1);
    drop(homes.lock_directory(&account).await.unwrap());
    let lock = root
        .join("harness-profiles")
        .join(String::from(account.profile_id))
        .join("profile.lock");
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
    let temp = tempfile::tempdir().unwrap();
    let parent = temp.path().join("real");
    fs::create_dir(&parent).unwrap();
    let alias = temp.path().join("alias");
    // A temporary root can itself use a macOS volume alias. Keep sibling links local.
    symlink(parent.file_name().unwrap(), &alias).unwrap();
    assert!(alias.is_dir());
    let root = alias.join("state");
    assert!(root.is_absolute());
    let homes = CodexHomeManager::new(root.clone(), alias.join("default"));
    let account = profile(3);
    let spec = homes.prepare_profile_home(&account).unwrap();
    let auth = spec.root_dir.join("auth.json");
    fs::write(
        &auth,
        br#"{"auth_mode":"chatgpt","tokens":{"account_id":"fixture","access_token":"fixture"}}"#,
    )
    .unwrap();
    fs::set_permissions(&auth, fs::Permissions::from_mode(0o600)).unwrap();
    codex_account_adapter::read_auth_file_fingerprint(&auth).unwrap();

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
    let invalid = CodexHomeManager::new(traversal, alias.join("default"));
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
fn auth_file_requires_private_mode_on_prepare_and_read() {
    let (_guard, root) = super::fixture_root();
    let homes = CodexHomeManager::new(root.clone(), root.join("default"));
    let account = profile(1);
    let auth = homes
        .prepare_profile_home(&account)
        .unwrap()
        .root_dir
        .join("auth.json");
    fs::write(
        &auth,
        br#"{"auth_mode":"chatgpt","tokens":{"account_id":"fixture","access_token":"fixture"}}"#,
    )
    .unwrap();
    fs::set_permissions(&auth, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(homes.prepare_profile_home(&account).is_err());
    assert!(codex_account_adapter::read_auth_file_fingerprint(&auth).is_err());
    fs::set_permissions(&auth, fs::Permissions::from_mode(0o600)).unwrap();
    homes.prepare_profile_home(&account).unwrap();
    codex_account_adapter::read_auth_file_fingerprint(&auth).unwrap();
}

#[test]
fn preparing_again_leaves_codex_socket_entries_and_targets_untouched() {
    let (_guard, root) = super::fixture_root();
    let homes = CodexHomeManager::new(root.clone(), root.join("default"));
    let account = profile(1);
    let spec = homes.prepare_profile_home(&account).unwrap();
    let socket = &spec.socket_path;
    let target = root.join("target");
    fs::write(&target, b"preserved").unwrap();
    let target = target.canonicalize().unwrap();
    let original = target.metadata().unwrap();
    symlink(&target, socket).unwrap();
    let link = socket.symlink_metadata().unwrap();

    assert_eq!(homes.prepare_profile_home(&account).unwrap(), spec);
    assert_eq!(socket.symlink_metadata().unwrap().ino(), link.ino());
    assert_eq!(fs::read_link(socket).unwrap(), target);
    assert_eq!(target.metadata().unwrap().ino(), original.ino());
    assert_eq!(fs::read(&target).unwrap(), b"preserved");

    fs::remove_file(&target).unwrap();
    assert_eq!(homes.prepare_profile_home(&account).unwrap(), spec);
    assert_eq!(socket.symlink_metadata().unwrap().ino(), link.ino());
    assert_eq!(fs::read_link(socket).unwrap(), target);
    assert_eq!(
        target.symlink_metadata().unwrap_err().kind(),
        std::io::ErrorKind::NotFound
    );

    fs::remove_file(socket).unwrap();
    drop(std::os::unix::net::UnixListener::bind(socket).unwrap());
    let leftover = socket.symlink_metadata().unwrap();
    assert_eq!(homes.prepare_profile_home(&account).unwrap(), spec);
    let after = socket.symlink_metadata().unwrap();
    assert!(after.file_type().is_socket());
    assert_eq!(after.ino(), leftover.ino());
}

#[tokio::test]
async fn profile_sync_survives_an_hour_and_cancellation_releases_the_queue() {
    for (label, expected) in [
        (
            "fixture",
            "Waiting: this account is being updated. Codex fixture",
        ),
        (
            "private@example.invalid",
            "Waiting: this account is being updated. Codex",
        ),
    ] {
        check_wait_notice(label, expected).await;
    }
}

async fn check_wait_notice(label: &str, expected: &str) {
    let (_guard, root) = super::fixture_root();
    let homes = CodexHomeManager::new(root.clone(), root.join("default"));
    let mut account = profile(1);
    account.label = label.to_owned().try_into().unwrap();
    let clock = super::manual_clock();
    use router_clock::RuntimeClock;
    use std::time::Duration;
    let (_, guard) = homes.prepare_locked_profile_home(&account).unwrap();
    let lines = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let capture = lines.clone();
    let mut sync = Box::pin(
        switchboard_account_profile_lock::ProfileLocks::with_wait_reporter(
            move |line| capture.lock().unwrap().push(line.to_owned()),
            homes.sync_profile_with_retry(
                &account,
                switchboard_account_contracts::WaitEnd::UntilFree,
                clock.as_ref(),
            ),
        ),
    );
    for pause in [100, 200, 400, 800, 1000, 1000] {
        let retry = clock.monotonic_now() + Duration::from_millis(pause);
        tokio::select! {
            _ = &mut sync => panic!("sync ended before release"),
            () = clock.not_due_check_now(retry) => {}
        }
        assert!(lines.lock().unwrap().is_empty());
        clock.advance(Duration::from_millis(pause)).unwrap();
    }
    clock.advance(Duration::from_millis(6500)).unwrap();
    for _ in 0..2 {
        let retry = clock.monotonic_now() + Duration::from_secs(1);
        tokio::select! {
            _ = &mut sync => panic!("sync ended before release"),
            () = clock.not_due_check_now(retry) => {}
        }
        assert_eq!(lines.lock().unwrap().as_slice(), [expected]);
        clock.advance(Duration::from_secs(58)).unwrap();
    }
    drop(sync);
    assert!(clock.active_waits().is_empty());
    drop(guard);
    homes
        .sync_profile_with_retry(
            &account,
            switchboard_account_contracts::WaitEnd::UntilFree,
            clock.as_ref(),
        )
        .await
        .unwrap();
}

/// "Private files": the login file and the lock are no link, have one name and mode 0600.
#[test]
fn a_linked_shared_or_readable_login_file_or_lock_is_refused() {
    for file in ["profile.lock", "auth.json"] {
        for damage in ["linked", "shared", "readable by others"] {
            let (_guard, root) = super::fixture_root();
            let homes = CodexHomeManager::new(root.clone(), root.join("default"));
            let profile = profile(1);
            let account = homes.prepare_profile_home(&profile).unwrap().root_dir;
            let path = account.join(file);
            if path.exists() {
                fs::remove_file(&path).unwrap();
            }
            let other = root.join("other");
            fs::write(&other, "kept").unwrap();
            fs::set_permissions(&other, fs::Permissions::from_mode(0o600)).unwrap();
            match damage {
                "linked" => symlink(&other, &path).unwrap(),
                "shared" => fs::hard_link(&other, &path).unwrap(),
                _ => {
                    fs::write(&path, "").unwrap();
                    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
                }
            }
            assert!(
                matches!(
                    homes.prepare_profile_home(&profile),
                    Err(Error::InvalidProfileDirectory { .. })
                ),
                "{file} {damage}"
            );
            assert_eq!(fs::read_to_string(&other).unwrap(), "kept");
        }
    }
}

/// "Private files": a folder that only groups others may have any mode, and one replaced
/// by a link is refused before anything is written behind the link.
#[test]
fn a_grouping_folder_may_have_any_mode_and_is_never_a_link() {
    for name in ["harness-profiles"] {
        let (_guard, root) = super::fixture_root();
        let homes = CodexHomeManager::new(root.clone(), root.join("default"));
        let profile = profile(1);
        homes.prepare_profile_home(&profile).unwrap();
        let grouping = root.join(name);
        for mode in [0o755, 0o750, 0o2700] {
            fs::set_permissions(&grouping, fs::Permissions::from_mode(mode)).unwrap();
            homes
                .prepare_profile_home(&profile)
                .unwrap_or_else(|error| panic!("{name} {mode:o}: {error}"));
        }
        fs::rename(&grouping, root.join("moved")).unwrap();
        let elsewhere = root.join("elsewhere");
        fs::create_dir(&elsewhere).unwrap();
        fs::set_permissions(&elsewhere, fs::Permissions::from_mode(0o700)).unwrap();
        symlink(&elsewhere, &grouping).unwrap();
        assert!(
            matches!(
                homes.prepare_profile_home(&profile),
                Err(Error::InvalidProfileDirectory { .. })
            ),
            "{name}"
        );
        assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 0, "{name}");
    }
}
