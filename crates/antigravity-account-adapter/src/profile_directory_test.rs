use super::*;
use crate::test_fixtures::{commercial, personal, private_root};
use std::os::unix::fs::{PermissionsExt, symlink};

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
    let profile = personal(1, 1);
    let home = homes.prepare_profile_home(&profile).unwrap();
    let profile_root = root
        .join("accounts/antigravity")
        .join(String::from(profile.profile_id));
    assert_eq!(home.home, profile_root.join("home"));
    assert_eq!(home.gemini_dir, home.home.join(".gemini"));
    assert_eq!(home.app_data_dir, home.home.join(".gemini/antigravity-cli"));
    for dir in [
        root.join("accounts"),
        root.join("accounts/antigravity"),
        profile_root,
        home.home.clone(),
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
            home.app_data_dir.join("plugins")
        ]
    );
    let sibling = homes.prepare_profile_home(&commercial(2)).unwrap();
    assert!(roots.iter().all(|r| !r.starts_with(&sibling.home)));
    assert!(
        !default_gemini.exists(),
        "the default directory is never created"
    );
}

#[test]
fn the_app_data_argument_is_relative_to_the_host_gemini_directory() {
    let (_dir, root, default_gemini) = private_root();
    let homes = AntigravityHomeManager::for_router_root(&root, default_gemini.clone()).unwrap();
    let home = homes.home_paths(&personal(1, 1)).unwrap();
    let relative = homes.app_data_dir_relative(&home).unwrap();
    assert!(
        relative.starts_with("../router/accounts/antigravity/"),
        "{relative}"
    );
    // Resolve the argument exactly as `agy` does: against `--gemini-dir`.
    let mut resolved = default_gemini;
    for part in Path::new(&relative).components() {
        match part {
            Component::ParentDir => {
                resolved.pop();
            }
            Component::Prefix(_)
            | Component::RootDir
            | Component::CurDir
            | Component::Normal(_) => {
                resolved.push(part);
            }
        }
    }
    assert_eq!(resolved, home.app_data_dir);
    for (from, to, expected) in [
        ("/a/b", "/a/c/d", "../c/d"),
        ("/a/./b", "/a/b/c", "c"),
        ("/a/b/../x", "/a/y", "../y"),
    ] {
        assert_eq!(
            relative_path_between(Path::new(from), Path::new(to)).unwrap(),
            expected
        );
    }
    for (from, to) in [("/a", "/a"), ("relative", "/a"), ("/a", "relative")] {
        assert!(relative_path_between(Path::new(from), Path::new(to)).is_err());
    }
}

#[test]
fn refuses_default_home_kind_wrong_harness_and_traversal() {
    let (_dir, root, default_gemini) = private_root();
    let homes = AntigravityHomeManager::for_router_root(&root, default_gemini.clone()).unwrap();
    let mut profile = personal(1, 1);
    profile.home = ProfileHomeKind::DefaultHome;
    assert!(matches!(
        homes.prepare_profile_home(&profile),
        Err(Error::DefaultHomeProtected)
    ));
    profile.home = ProfileHomeKind::ManagedIsolated;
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
        root.join("accounts/antigravity/profile/home/.gemini"),
        base.clone(),
    ] {
        assert!(
            matches!(
                AntigravityHomeManager::for_router_root(&root, default_gemini.clone()),
                Err(Error::DefaultHomeProtected)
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
        Err(Error::DefaultHomeProtected)
    ));
}

#[test]
fn refuses_shared_setgid_foreign_mode_and_linked_ancestors() {
    for (component, bad) in [
        ("accounts", 0o755),
        ("accounts/antigravity", 0o2700),
        ("profile", 0o750),
        ("home", 0o711),
        ("gemini", 0o700 | 0o1000),
        ("app-data", 0o500),
    ] {
        let (_dir, root, default_gemini) = private_root();
        let homes = AntigravityHomeManager::for_router_root(&root, default_gemini).unwrap();
        let profile = personal(1, 1);
        let home = homes.prepare_profile_home(&profile).unwrap();
        let path = match component {
            "profile" => home.home.parent().unwrap().to_path_buf(),
            "home" => home.home.clone(),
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
                let home = homes.prepare_profile_home(&personal(1, 1)).unwrap();
                fs::remove_dir(home.app_data_dir.join("skills")).unwrap();
                fs::remove_dir(home.app_data_dir.join("plugins")).unwrap();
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
                homes.prepare_profile_home(&personal(1, 1)),
                Err(Error::InvalidProfileDirectory { .. })
            ),
            "{component}"
        );
        assert_eq!(fs::read_dir(&target).unwrap().count(), 0, "{component}");
    }
}

#[test]
fn profile_lock_is_exclusive_per_profile_and_refuses_unsafe_files() {
    let (_dir, root, default_gemini) = private_root();
    let homes = AntigravityHomeManager::for_router_root(&root, default_gemini).unwrap();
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
    let home = homes.home_paths(&first).unwrap().home;
    let lock = home.parent().unwrap().join("profile.lock");
    assert_eq!(mode(&lock), 0o600);
    assert!(!home.join("profile.lock").exists());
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
