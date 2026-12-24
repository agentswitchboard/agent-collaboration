use super::*;
use std::{
    collections::BTreeMap,
    fs as disk,
    os::unix::{
        fs::{MetadataExt, PermissionsExt, symlink},
        net::UnixListener,
    },
    path::PathBuf,
};
use switchboard_account_contracts::WorkspaceSkillFile;

fn root() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    mode(&root, 0o700);
    (dir, root)
}
fn mode(path: &Path, mode: u32) {
    disk::set_permissions(path, disk::Permissions::from_mode(mode)).unwrap();
}
fn bundle(revision: u64) -> WorkspaceSkillBundle {
    let skills = ["alpha", "beta"]
        .into_iter()
        .map(|name| WorkspaceSkillSpec {
            name: name.into(),
            relative_files: ["SKILL.md", "refs/page.txt"]
                .into_iter()
                .map(|path| WorkspaceSkillFile {
                    path: path.into(),
                    content: format!("{revision} {name} {path}"),
                })
                .collect(),
        })
        .collect::<Vec<_>>();
    WorkspaceSkillBundle {
        revision,
        expected_digest: workspace_skill_bundle_digest(&skills).unwrap(),
        skills,
    }
}

fn snapshot(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut result = BTreeMap::new();
    for entry in disk::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let meta = disk::symlink_metadata(&path).unwrap();
        if meta.is_dir() {
            assert_eq!(meta.mode() & 0o7777, 0o700);
            result.insert(path.clone(), Vec::new());
            result.extend(snapshot(&path));
        } else {
            assert!(meta.is_file());
            assert_eq!((meta.mode() & 0o7777, meta.nlink()), (0o600, 1));
            result.insert(path.clone(), disk::read(&path).unwrap());
        }
    }
    result
}

fn expected(root: &Path, bundle: &WorkspaceSkillBundle) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut result = BTreeMap::new();
    for skill in &bundle.skills {
        let dir = root.join(MANAGED).join(&skill.name);
        result.insert(dir.clone(), Vec::new());
        result.insert(dir.join("refs"), Vec::new());
        for file in &skill.relative_files {
            result.insert(dir.join(&file.path), file.content.as_bytes().to_vec());
        }
    }
    result
}

#[test]
fn every_interruption_leaves_a_complete_namespace_or_a_visible_gap_and_retry_converges() {
    let old = bundle(1);
    let new = bundle(2);
    for replacing in [false, true] {
        let mut stop = 1;
        loop {
            let (_guard, path) = root();
            if replacing {
                apply_workspace_skill_bundle(&path, &old).unwrap();
            }
            let mut steps = 0;
            let result = publish(&path, &new, &mut || {
                steps += 1;
                if steps == stop {
                    return Err(Error::Staging);
                }
                Ok(())
            });
            if result.is_ok() {
                assert_eq!(steps + 1, stop);
                assert!(steps >= 12);
                eprintln!("replacing={replacing} interrupted steps={steps}");
                break;
            }
            assert!(matches!(result, Err(Error::Staging)), "{result:?}");
            let report =
                inspect_workspace_skill_projection(&path, 2, &new.expected_digest).unwrap();
            let live = path.join(MANAGED);
            if live.exists() {
                let files = snapshot(&live);
                let complete = files == expected(&path, &new);
                assert!(complete || (replacing && files == expected(&path, &old)));
                assert_eq!(report.state == ProjectionState::Projected, complete);
            } else {
                assert_eq!(report.state, ProjectionState::Unprojected);
            }
            assert_eq!(
                apply_workspace_skill_bundle(&path, &new).unwrap().state,
                ProjectionState::Projected
            );
            assert_eq!(snapshot(&live), expected(&path, &new));
            assert_eq!(disk::read_dir(&path).unwrap().count(), 2);
            stop += 1;
        }
    }
}

#[test]
fn fresh_inspection_detects_each_kind_of_drift_and_unsafe_children_block_replacement() {
    for fault in [
        "edit",
        "add",
        "missing",
        "extra_dir",
        "mode",
        "hardlink",
        "symlink",
        "socket",
        "skill_missing",
        "dir_mode",
    ] {
        let (_guard, path) = root();
        let wanted = bundle(1);
        apply_workspace_skill_bundle(&path, &wanted).unwrap();
        let managed = path.join(MANAGED);
        let file = managed.join("alpha/SKILL.md");
        let extra = managed.join("extra.tmp");
        let mut listener = None;
        match fault {
            "edit" => disk::write(&file, "edited").unwrap(),
            "add" => {
                disk::write(&extra, "new").unwrap();
                mode(&extra, 0o600);
            }
            "extra_dir" => {
                disk::create_dir(&extra).unwrap();
                mode(&extra, 0o700);
            }
            "missing" => disk::remove_file(&file).unwrap(),
            "skill_missing" => disk::rename(managed.join("beta"), path.join("missing")).unwrap(),
            "mode" => mode(&file, 0o644),
            "dir_mode" => mode(&managed, 0o755),
            "hardlink" => disk::hard_link(&file, path.join("alias")).unwrap(),
            "symlink" => symlink(&file, &extra).unwrap(),
            "socket" => listener = Some(UnixListener::bind(&extra).unwrap()),
            _ => panic!("unknown drift fixture {fault}"),
        }
        let report = inspect_workspace_skill_projection(&path, 1, &wanted.expected_digest).unwrap();
        assert_eq!(report.state, ProjectionState::DriftDetected, "{fault}");
        if fault == "edit" {
            assert!(
                report
                    .observed_digest
                    .is_some_and(|value| value != wanted.expected_digest)
            );
        }
        if matches!(
            fault,
            "mode" | "hardlink" | "symlink" | "socket" | "dir_mode"
        ) {
            let inode = file.metadata().unwrap().ino();
            assert!(apply_workspace_skill_bundle(&path, &bundle(2)).is_err());
            assert_eq!(file.metadata().unwrap().ino(), inode);
            assert_eq!(disk::read_to_string(&file).unwrap(), "1 alpha SKILL.md");
        }
        drop(listener);
    }
}

#[test]
fn unsafe_roots_namespace_and_lock_are_refused_before_any_write() {
    for fault in [
        "root",
        "ancestor",
        "managed",
        "lock",
        "hardlink",
        "permissions",
        "public",
        "digest",
        "ancestor_traversal",
    ] {
        let (_guard, base) = root();
        let real = base.join("real");
        disk::create_dir(&real).unwrap();
        mode(&real, 0o700);
        let mut target = real.clone();
        let mut input = bundle(1);
        let alias = base.join("alias");
        let sentinel = base.join("sentinel");
        disk::write(&sentinel, "manual").unwrap();
        mode(&sentinel, 0o600);
        match fault {
            "root" => {
                symlink(&real, &alias).unwrap();
                target = alias;
            }
            "ancestor" => {
                symlink(&base, &alias).unwrap();
                target = alias.join("real");
            }
            "managed" => symlink(&base, real.join(MANAGED)).unwrap(),
            "lock" => symlink(&sentinel, real.join(LOCK)).unwrap(),
            "hardlink" => disk::hard_link(&sentinel, real.join(LOCK)).unwrap(),
            "permissions" | "public" => {
                disk::create_dir(real.join(MANAGED)).unwrap();
                mode(
                    &real.join(MANAGED),
                    if fault == "permissions" { 0o755 } else { 0o777 },
                );
            }
            "digest" => input.expected_digest = "0".repeat(128),
            "ancestor_traversal" => target = real.join("../real"),
            _ => panic!("unknown refusal fixture {fault}"),
        }
        let names = || {
            disk::read_dir(&real)
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .collect::<Vec<_>>()
        };
        let before = names();
        assert!(
            apply_workspace_skill_bundle(&target, &input).is_err(),
            "{fault}"
        );
        assert_eq!(names(), before);
        assert_eq!(disk::read(&sentinel).unwrap(), b"manual");
    }
}

#[test]
fn concurrent_publications_serialize_and_empty_bundle_clears_only_managed_files() {
    let (_guard, path) = root();
    let manual = path.join(".switchboard.managed.old.manual");
    disk::create_dir(&manual).unwrap();
    std::thread::scope(|scope| {
        for i in 0..5 {
            let path = &path;
            scope.spawn(move || {
                let input = bundle(i);
                let report = apply_workspace_skill_bundle(path, &input).unwrap();
                assert_eq!(report.state, ProjectionState::Projected);
                assert_eq!(report.observed_digest, Some(input.expected_digest));
            });
        }
    });
    let empty = WorkspaceSkillBundle {
        revision: 6,
        skills: Vec::new(),
        expected_digest: workspace_skill_bundle_digest(&[]).unwrap(),
    };
    assert_eq!(
        apply_workspace_skill_bundle(&path, &empty).unwrap().state,
        ProjectionState::Projected
    );
    assert!(snapshot(&path.join(MANAGED)).is_empty());
    assert!(manual.is_dir());
}

#[test]
fn roots_are_absolute_private_owned_and_stably_deduplicated() {
    let (_guard, path) = root();
    let roots = vec![path.clone(), path.clone()];
    assert_eq!(
        resolve_profile_skill_roots(&roots, None).unwrap(),
        std::slice::from_ref(&path)
    );
    assert!(resolve_profile_skill_roots(&["relative".into()], None).is_err());
    assert!(resolve_profile_skill_roots(&[path.join("..")], None).is_err());
    mode(&path, 0o755);
    assert!(resolve_profile_skill_roots(&roots, None).is_err());
    // System root is owned by a different uid on a developer Mac.
    if rustix::process::geteuid().as_raw() != 0 {
        assert!(resolve_profile_skill_roots(&[PathBuf::from("/")], None).is_err());
    }
}

#[cfg(target_os = "macos")]
#[test]
fn macos_var_alias_permits_real_roots_but_no_links_below_it() {
    // Use the system temp location even when the test runner overrides TMPDIR.
    let output = std::process::Command::new("/usr/bin/getconf")
        .arg("DARWIN_USER_TEMP_DIR")
        .output()
        .unwrap();
    assert!(output.status.success());
    let temp = String::from_utf8(output.stdout).unwrap();
    let temp = Path::new(temp.trim());
    let alias = Path::new("/var").join(
        temp.strip_prefix("/var")
            .or_else(|_| temp.strip_prefix("/private/var"))
            .unwrap(),
    );
    let fixture = tempfile::tempdir_in(alias).unwrap();
    let home = fixture.path();
    assert!(home.starts_with("/var"));
    let router = home.join("router");
    let accounts = router.join("accounts");
    let skills = accounts.join("skills");
    let managed = skills.join(MANAGED);
    let agents = home.join(".agents");
    let shared = agents.join("skills");
    for dir in [&router, &accounts, &skills, &agents, &shared] {
        disk::create_dir(dir).unwrap();
        mode(dir, 0o700);
    }
    mode(&shared, 0o755);
    let list = || resolve_profile_skill_roots(std::slice::from_ref(&skills), Some(home));
    assert_eq!(list().unwrap(), [skills.clone(), shared.clone()]);
    let original = bundle(1);
    let report = apply_workspace_skill_bundle(&skills, &original).unwrap();
    assert_eq!(report.state, ProjectionState::Projected);
    assert_eq!(snapshot(&managed), expected(&skills, &original));

    // Each link points to the very same safe inode. Following it would make
    // all ownership, mode and digest checks pass.
    let saved = home.join("saved");
    for path in [&router, &accounts, &skills, &managed, &agents, &shared] {
        disk::rename(path, &saved).unwrap();
        symlink(&saved, path).unwrap();
        if path != &managed {
            assert!(list().is_err(), "listed {}", path.display());
        }
        if path.starts_with(&router) {
            assert!(
                apply_workspace_skill_bundle(&skills, &bundle(2)).is_err(),
                "published through {}",
                path.display()
            );
        }
        disk::remove_file(path).unwrap();
        disk::rename(&saved, path).unwrap();
        assert_eq!(snapshot(&managed), expected(&skills, &original));
    }
}
