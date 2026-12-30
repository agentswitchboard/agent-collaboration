use super::*;
use crate::test_fixtures::{api_key_profile, oauth_profile, private_root};
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};

fn mode(path: &Path) -> u32 {
    fs::symlink_metadata(path).unwrap().mode() & 0o7777
}

fn set_mode(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

#[test]
fn prepares_the_full_private_chain_and_the_profiles_own_skill_roots() {
    let (_dir, root, default_gemini) = private_root();
    let homes = AntigravityHomeManager::for_router_root(&root, default_gemini.clone()).unwrap();
    let profile = oauth_profile(1, 1);
    let home = homes.prepare_profile_home(&profile).unwrap();
    let profile_root = root
        .join("accounts/antigravity")
        .join(String::from(profile.profile_id));
    assert_eq!(home.home, profile_root);
    assert_eq!(home.gemini_dir, home.home.join("gemini"));
    assert_eq!(home.app_data_dir, home.home.join("gemini/app-data"));
    for dir in [
        root.join("accounts"),
        root.join("accounts/antigravity"),
        profile_root,
        home.gemini_dir.clone(),
        home.app_data_dir.clone(),
    ] {
        assert_eq!(mode(&dir), 0o700, "{}", dir.display());
    }
    let roots = homes.profile_skill_read_only_roots(&profile).unwrap();
    assert_eq!(
        roots,
        vec![
            home.app_data_dir.join("skills"),
            home.gemini_dir.join("config/skills"),
            home.gemini_dir.join("config/plugins")
        ]
    );
    let sibling = homes.prepare_profile_home(&api_key_profile(2)).unwrap();
    assert!(roots.iter().all(|r| !r.starts_with(&sibling.home)));
    assert!(
        !default_gemini.exists(),
        "the default directory is never created"
    );
}

#[test]
fn refuses_wrong_harness_and_traversal() {
    let (_dir, root, default_gemini) = private_root();
    let homes = AntigravityHomeManager::for_router_root(&root, default_gemini.clone()).unwrap();
    let mut profile = oauth_profile(1, 1);
    profile.harness = AccountHarnessKind::Claude;
    assert!(matches!(
        homes.home_paths(&profile),
        Err(Error::WrongHarness)
    ));
    for bad_root in [root.join("../x"), PathBuf::from("relative/router")] {
        assert!(
            AntigravityHomeManager::for_router_root(&bad_root, default_gemini.clone()).is_err()
        );
    }
    assert!(AntigravityHomeManager::for_router_root(&root, PathBuf::from(".gemini")).is_err());
    assert!(!root.join("accounts").exists());
}

#[test]
fn refuses_every_overlap_with_the_default_gemini_directory() {
    let (dir, root, _) = private_root();
    let base = dir.path().canonicalize().unwrap();
    for default_gemini in [
        root.join("accounts/antigravity"),
        root.join("accounts"),
        root.clone(),
        root.join("accounts/antigravity/profile/gemini"),
        base.clone(),
    ] {
        assert!(
            matches!(
                AntigravityHomeManager::for_router_root(&root, default_gemini.clone()),
                Err(Error::GeminiDirectoryOverlap)
            ),
            "{}",
            default_gemini.display()
        );
    }
    // A link that resolves the default directory into the managed area is refused too.
    fs::create_dir_all(root.join("accounts/antigravity")).unwrap();
    let alias = base.join("alias-gemini");
    symlink(root.join("accounts/antigravity"), &alias).unwrap();
    assert!(matches!(
        AntigravityHomeManager::for_router_root(&root, alias),
        Err(Error::GeminiDirectoryOverlap)
    ));
}

#[test]
fn refuses_shared_setgid_foreign_mode_and_linked_ancestors() {
    for (component, bad) in [
        ("profile", 0o750),
        ("gemini", 0o700 | 0o1000),
        ("app-data", 0o500),
    ] {
        let (_dir, root, default_gemini) = private_root();
        let homes = AntigravityHomeManager::for_router_root(&root, default_gemini).unwrap();
        let profile = oauth_profile(1, 1);
        let home = homes.prepare_profile_home(&profile).unwrap();
        let path = match component {
            "profile" => home.home.clone(),
            "gemini" => home.gemini_dir.clone(),
            "app-data" => home.app_data_dir.clone(),
            other => root.join(other),
        };
        set_mode(&path, bad);
        assert_eq!(
            mode(&path),
            bad,
            "filesystem did not retain {component} {bad:o}"
        );
        assert!(
            matches!(
                homes.prepare_profile_home(&profile),
                Err(Error::InvalidProfileDirectory { .. })
            ),
            "{component} {bad:o}"
        );
        set_mode(&path, 0o700);
    }
    for component in ["accounts", "accounts/antigravity", "gemini"] {
        let (dir, root, default_gemini) = private_root();
        let target = dir.path().join("elsewhere");
        fs::create_dir(&target).unwrap();
        set_mode(&target, 0o700);
        let homes = AntigravityHomeManager::for_router_root(&root, default_gemini).unwrap();
        let link = match component {
            "gemini" => {
                let home = homes.prepare_chain(&oauth_profile(1, 1)).unwrap();
                fs::remove_dir(&home.app_data_dir).unwrap();
                fs::remove_dir(&home.gemini_dir).unwrap();
                home.gemini_dir
            }
            "accounts/antigravity" => {
                fs::create_dir(root.join("accounts")).unwrap();
                set_mode(&root.join("accounts"), 0o700);
                root.join(component)
            }
            other => root.join(other),
        };
        symlink(&target, &link).unwrap();
        assert!(
            matches!(
                homes.prepare_profile_home(&oauth_profile(1, 1)),
                Err(Error::InvalidProfileDirectory { .. })
            ),
            "{component}"
        );
        assert_eq!(fs::read_dir(&target).unwrap().count(), 0, "{component}");
    }
}

#[test]
fn prepare_profile_home_respects_the_launch_lock_before_syncing_instructions() {
    let (_dir, root, default_home) = private_root();
    fs::create_dir(&default_home).unwrap();
    let instructions = default_home.join("GEMINI.md");
    fs::write(&instructions, "personal instructions").unwrap();
    let profile = api_key_profile(1);
    let homes = AntigravityHomeManager::for_router_root(&root, default_home.clone()).unwrap();
    let guard = homes.acquire_lock(&profile).unwrap();
    let target = homes
        .home_paths(&profile)
        .unwrap()
        .gemini_dir
        .join("GEMINI.md");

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
fn prepare_profile_home_refuses_setup_tokens_before_writing() {
    let (_dir, root, default_home) = private_root();
    let mut profile = oauth_profile(1, 1);
    profile.auth_method = HarnessAuthMethod::SetupToken;
    assert!(matches!(
        crate::prepare_profile_home(&root, default_home, &profile),
        Err(Error::AuthMethodMismatch)
    ));
    assert!(!root.join("accounts").try_exists().unwrap());
}

#[test]
fn profile_lock_is_exclusive_per_profile_and_refuses_unsafe_files() {
    let (_dir, root, default_gemini) = private_root();
    let homes = AntigravityHomeManager::for_router_root(&root, default_gemini).unwrap();
    let (first, second) = (oauth_profile(1, 1), oauth_profile(2, 1));
    let guard = homes.acquire_lock(&first).unwrap();
    assert!(matches!(
        homes.acquire_lock(&first),
        Err(Error::DirectoryLockBusy)
    ));
    let other = homes.acquire_lock(&second).unwrap();
    drop(guard);
    drop(homes.acquire_lock(&first).unwrap());
    drop(other);
    let home = homes.home_paths(&first).unwrap().home;
    let lock = home.join("profile.lock");
    assert_eq!(mode(&lock), 0o600);
    assert!(!home.join("gemini/profile.lock").exists());
    assert!(!root.join("host.lock").exists());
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

#[test]
fn sync_reuses_both_probe_links_without_replacing_profile_state() {
    let (_dir, root, default_gemini) = private_root();
    let homes = AntigravityHomeManager::for_router_root(&root, default_gemini).unwrap();
    let profile = oauth_profile(1, 1);
    let home = homes.sync_profile(&profile).unwrap().home;
    let gemini = home.home.join(".probe-home/.gemini");
    let cli = home.gemini_dir.join("antigravity-cli");
    assert_eq!(fs::read_link(&gemini).unwrap(), home.gemini_dir);
    assert_eq!(fs::read_link(&cli).unwrap(), home.app_data_dir);
    let inode = |path: &Path| fs::symlink_metadata(path).unwrap().ino();
    let token = home.app_data_dir.join("antigravity-oauth-token");
    fs::write(&token, b"private").unwrap();
    set_mode(&token, 0o600);
    let before = [inode(&gemini), inode(&cli), inode(&token)];
    homes.sync_profile(&profile).unwrap();
    assert_eq!([inode(&gemini), inode(&cli), inode(&token)], before);
    assert_eq!(fs::read(&token).unwrap(), b"private");
}

#[test]
fn occupied_probe_paths_are_refused_and_never_replaced() {
    for relative in [
        ".probe-home",
        ".probe-home/.gemini",
        "gemini/antigravity-cli",
    ] {
        let (dir, root, default_gemini) = private_root();
        let homes = AntigravityHomeManager::for_router_root(&root, default_gemini).unwrap();
        let profile = oauth_profile(1, 1);
        let home = homes.prepare_chain(&profile).unwrap();
        let path = home.home.join(relative);
        if relative == ".probe-home/.gemini" {
            ensure_private_directory(&home.home.join(".probe-home")).unwrap();
        }
        let other = dir.path().join("outside");
        fs::create_dir(&other).unwrap();
        set_mode(&other, 0o700);
        symlink(&other, &path).unwrap();
        assert!(homes.sync_profile(&profile).is_err());
        assert_eq!(fs::read_link(&path).unwrap(), other);
        assert_eq!(fs::read_dir(&other).unwrap().count(), 0);
        fs::remove_file(&path).unwrap();
        fs::write(&path, b"existing").unwrap();
        assert!(homes.sync_profile(&profile).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"existing");
    }
}

/// "Private files": the login file and the lock are no link, have one name and mode 0600.
#[test]
fn a_linked_shared_or_readable_login_file_or_lock_is_refused() {
    for file in [
        "profile.lock",
        "gemini/app-data/antigravity-oauth-token",
        "gemini/app-data/antigravity-oauth-token-unified",
        "gemini/app-data/antigravity-oauth-token-unified-session",
        "gemini/app-data/jetski_state.pbtxt",
        "gemini/config/config.json",
    ] {
        for damage in ["linked", "shared", "readable by others"] {
            let (_dir, root, default_gemini) = private_root();
            let homes = AntigravityHomeManager::for_router_root(&root, default_gemini).unwrap();
            let profile = oauth_profile(1, 1);
            let account = homes.prepare_profile_home(&profile).unwrap().home;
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
    for name in ["accounts", "accounts/antigravity"] {
        let (_dir, root, default_gemini) = private_root();
        let homes = AntigravityHomeManager::for_router_root(&root, default_gemini).unwrap();
        let profile = oauth_profile(1, 1);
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

#[test]
fn either_oauth_name_excludes_api_keys_and_neither_hides_an_unsafe_sibling() {
    for name in ["antigravity-oauth-token-unified", "antigravity-oauth-token"] {
        let (_dir, root, default_gemini) = private_root();
        let homes = AntigravityHomeManager::for_router_root(&root, default_gemini).unwrap();
        let mut profile = oauth_profile(1, 1);
        let home = homes.prepare_profile_home(&profile).unwrap();
        let path = home.app_data_dir.join(name);
        fs::write(&path, "local").unwrap();
        set_mode(&path, 0o600);
        homes.prepare_profile_home(&profile).unwrap();
        profile.auth_method = HarnessAuthMethod::ApiKey;
        assert!(matches!(
            homes.prepare_profile_home(&profile),
            Err(Error::AuthMethodMismatch)
        ));
        profile.auth_method = HarnessAuthMethod::OAuth;
        symlink(
            &path,
            home.app_data_dir
                .join("antigravity-oauth-token-unified-session"),
        )
        .unwrap();
        assert!(matches!(
            homes.prepare_profile_home(&profile),
            Err(Error::InvalidProfileDirectory { .. })
        ));
    }
}

#[test]
fn managed_project_is_local_and_an_existing_project_survives_sync() {
    let (_dir, root, default_gemini) = private_root();
    let homes = AntigravityHomeManager::for_router_root(&root, default_gemini).unwrap();
    let profile = oauth_profile(1, 1);
    let home = homes.prepare_profile_home(&profile).unwrap();
    let project = home
        .gemini_dir
        .join("config/projects/default-cli-project.json");
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&fs::read(&project).unwrap()).unwrap(),
        serde_json::json!({"id":"default-cli-project","name":"CLI Project","projectResources":{}})
    );
    fs::write(&project, "user settings").unwrap();
    homes.sync_profile(&profile).unwrap();
    assert_eq!(fs::read_to_string(&project).unwrap(), "user settings");
    fs::remove_file(&project).unwrap();
    symlink(root.join("outside"), &project).unwrap();
    assert!(homes.sync_profile(&profile).is_err());
    assert!(!root.join("outside").exists());
}
