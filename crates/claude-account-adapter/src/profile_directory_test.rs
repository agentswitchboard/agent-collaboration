use super::*;
use crate::test_fixtures::{api_key_profile, personal, private_root};
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};

fn mode(path: &Path) -> u32 {
    fs::symlink_metadata(path).unwrap().mode() & 0o7777
}

fn set_mode(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

#[test]
fn prepares_the_full_private_chain_and_the_profiles_own_skill_roots() {
    let (_dir, root, default_home) = private_root();
    let homes = ClaudeHomeManager::for_router_root(&root, default_home).unwrap();
    let profile = personal(1, 1);
    let home = homes.prepare_profile_home(&profile).unwrap();
    let profile_root = root
        .join("accounts/claude")
        .join(String::from(profile.profile_id));
    assert_eq!(home.config_dir, profile_root.join("config"));
    for dir in [
        root.join("accounts"),
        root.join("accounts/claude"),
        profile_root,
        home.config_dir.clone(),
    ] {
        assert_eq!(mode(&dir), 0o700, "{}", dir.display());
    }
    let roots = homes.profile_skill_read_only_roots(&profile).unwrap();
    assert_eq!(
        roots,
        vec![
            home.config_dir.join("skills"),
            home.config_dir.join("plugins")
        ]
    );
    let sibling = homes.prepare_profile_home(&api_key_profile(2)).unwrap();
    assert!(roots.iter().all(|r| !r.starts_with(&sibling.config_dir)));
}

#[test]
fn refuses_wrong_harness_and_traversal() {
    let (_dir, root, default_home) = private_root();
    let homes = ClaudeHomeManager::for_router_root(&root, default_home.clone()).unwrap();
    let mut profile = personal(1, 1);
    profile.harness = AccountHarnessKind::Codex;
    assert!(matches!(
        homes.home_paths(&profile),
        Err(Error::WrongHarness)
    ));
    assert!(ClaudeHomeManager::for_router_root(&root.join("../x"), default_home).is_err());
    assert!(!root.join("accounts").exists());
}

#[test]
fn refuses_every_overlap_with_the_default_home() {
    let (dir, root, _) = private_root();
    for default_home in [
        root.join("accounts/claude"),
        root.join("accounts"),
        root.clone(),
        root.join("accounts/claude/profile/config"),
        dir.path().to_path_buf(),
    ] {
        assert!(
            matches!(
                ClaudeHomeManager::for_router_root(&root, default_home.clone()),
                Err(Error::DefaultHomeProtected)
            ),
            "{}",
            default_home.display()
        );
    }
    // A link that resolves the default home into the managed area is refused too.
    fs::create_dir_all(root.join("accounts/claude")).unwrap();
    let alias = dir.path().join("alias-home");
    symlink(root.join("accounts/claude"), &alias).unwrap();
    assert!(matches!(
        ClaudeHomeManager::for_router_root(&root, alias),
        Err(Error::DefaultHomeProtected)
    ));
}

#[test]
fn refuses_shared_setgid_foreign_mode_and_linked_ancestors() {
    for (component, bad) in [("profile", 0o750), ("config", 0o500)] {
        let (_dir, root, default_home) = private_root();
        let homes = ClaudeHomeManager::for_router_root(&root, default_home).unwrap();
        let profile = personal(1, 1);
        let home = homes.prepare_profile_home(&profile).unwrap();
        let path = match component {
            "profile" => home.config_dir.parent().unwrap().to_path_buf(),
            "config" => home.config_dir.clone(),
            other => root.join(other),
        };
        set_mode(&path, bad);
        assert!(
            matches!(
                homes.prepare_profile_home(&profile),
                Err(Error::InvalidProfileDirectory { .. })
            ),
            "{component} {bad:o}"
        );
        set_mode(&path, 0o700);
    }
    for component in ["accounts", "accounts/claude"] {
        let (dir, root, default_home) = private_root();
        let target = dir.path().join("elsewhere");
        fs::create_dir(&target).unwrap();
        set_mode(&target, 0o700);
        if component == "accounts/claude" {
            fs::create_dir(root.join("accounts")).unwrap();
            set_mode(&root.join("accounts"), 0o700);
        }
        symlink(&target, root.join(component)).unwrap();
        let homes = ClaudeHomeManager::for_router_root(&root, default_home).unwrap();
        assert!(
            matches!(
                homes.prepare_profile_home(&personal(1, 1)),
                Err(Error::InvalidProfileDirectory { .. })
            ),
            "{component}"
        );
    }
}

#[test]
fn prepare_profile_home_respects_the_launch_lock_before_syncing_instructions() {
    let (_dir, root, default_home) = private_root();
    fs::create_dir(&default_home).unwrap();
    let instructions = default_home.join("CLAUDE.md");
    fs::write(&instructions, "personal instructions").unwrap();
    let profile = api_key_profile(1);
    let homes = ClaudeHomeManager::for_router_root(&root, default_home.clone()).unwrap();
    let guard = homes.acquire_lock(&profile).unwrap();
    let target = homes
        .home_paths(&profile)
        .unwrap()
        .config_dir
        .join("CLAUDE.md");

    assert!(matches!(
        crate::prepare_profile_home(&root, default_home.clone(), &profile),
        Err(Error::DirectoryLockBusy)
    ));
    assert!(!target.try_exists().unwrap());
    drop(guard);
    crate::prepare_profile_home(&root, default_home, &profile).unwrap();
    assert_eq!(fs::read_link(target).unwrap(), instructions);
}

#[test]
fn profile_lock_is_exclusive_per_profile_and_refuses_unsafe_files() {
    let (_dir, root, default_home) = private_root();
    let homes = ClaudeHomeManager::for_router_root(&root, default_home).unwrap();
    let (first, second) = (personal(1, 1), personal(2, 1));
    let guard = homes.acquire_lock(&first).unwrap();
    assert!(matches!(
        homes.acquire_lock(&first),
        Err(Error::DirectoryLockBusy)
    ));
    let other = homes.acquire_lock(&second).unwrap();
    drop(guard);
    drop(homes.acquire_lock(&first).unwrap());
    drop(other);
    let lock = homes
        .home_paths(&first)
        .unwrap()
        .config_dir
        .parent()
        .unwrap()
        .join("profile.lock");
    assert_eq!(mode(&lock), 0o600);
    assert!(
        !homes
            .home_paths(&first)
            .unwrap()
            .config_dir
            .join("profile.lock")
            .exists()
    );
    let link = lock.with_file_name("hard.lock");
    fs::hard_link(&lock, &link).unwrap();
    assert!(matches!(
        homes.acquire_lock(&first),
        Err(Error::InvalidProfileDirectory { .. })
    ));
    fs::remove_file(&link).unwrap();
    set_mode(&lock, 0o644);
    assert!(homes.acquire_lock(&first).is_err());
    fs::remove_file(&lock).unwrap();
    symlink(root.join("elsewhere.lock"), &lock).unwrap();
    assert!(homes.acquire_lock(&first).is_err());
    assert!(!root.join("elsewhere.lock").exists());
}

/// "Private files": the login file and the lock are no link, have one name and mode 0600.
#[test]
fn a_linked_shared_or_readable_login_file_or_lock_is_refused() {
    for file in ["profile.lock", "config/.credentials.json"] {
        for damage in ["linked", "shared", "readable by others"] {
            let (_dir, root, default_home) = private_root();
            let homes = ClaudeHomeManager::for_router_root(&root, default_home).unwrap();
            let profile = personal(1, 1);
            let account = homes
                .prepare_profile_home(&profile)
                .unwrap()
                .config_dir
                .parent()
                .unwrap()
                .to_path_buf();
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
    for name in ["accounts", "accounts/claude"] {
        let (_dir, root, default_home) = private_root();
        let homes = ClaudeHomeManager::for_router_root(&root, default_home).unwrap();
        let profile = personal(1, 1);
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
