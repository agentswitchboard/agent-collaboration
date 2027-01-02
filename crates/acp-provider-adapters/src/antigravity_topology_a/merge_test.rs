use super::*;
use crate::antigravity_topology_a::TOPOLOGY_A_SHARED_ENTRIES;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::fs::symlink;

#[test]
fn history_preserves_target_prefix_and_appends_only_missing_lines() {
    // Walk all 16 x 16 pairs in a fixed seeded permutation.
    let histories = [
        "",
        "a",
        "a\n",
        "b\r\n",
        "a\na",
        "a\nb\n",
        "b\na",
        "\n",
        "\r\n",
        "ö",
        "雨\n",
        "雨\r\na",
        "a\n\nb",
        "ö\nö\n",
        "b\r\n雨\r\n",
        "a\nb\nö\n雨",
    ];
    let mut seed = 73_u8;
    let mut visited = std::collections::BTreeSet::new();
    for _ in 0..256 {
        seed = seed.wrapping_mul(5).wrapping_add(1);
        let target = histories[usize::from(seed >> 4)];
        let source = histories[usize::from(seed & 15)];
        let mut plan = MergePlan::default();
        let merged = merge_plan::history(target.to_owned(), source, &mut plan);
        assert!(merged.starts_with(target));
        let expected: Vec<_> = target
            .lines()
            .chain(
                source
                    .lines()
                    .filter(|line| !target.lines().any(|old| old == *line)),
            )
            .collect();
        assert_eq!(
            merged.lines().collect::<Vec<_>>(),
            expected,
            "{target:?} + {source:?}"
        );
        assert_eq!(plan.target_lines_kept, target.lines().count());
        assert_eq!(
            plan.target_lines_kept + plan.source_lines_appended,
            merged.lines().count()
        );
        assert_eq!(
            plan.source_lines_appended + plan.source_lines_already_present,
            source.lines().count()
        );
        let mut retry = MergePlan::default();
        assert_eq!(
            merge_plan::history(merged.clone(), source, &mut retry),
            merged
        );
        assert_eq!(retry.source_lines_appended, 0);
        visited.insert((target, source));
    }
    assert_eq!(visited.len(), 256);
}
fn snapshot(path: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut tree = BTreeMap::new();
    for entry in fs::read_dir(path).unwrap() {
        let child = entry.unwrap().path();
        let bytes = if child.is_symlink() {
            fs::read_link(&child)
                .unwrap()
                .into_os_string()
                .into_encoded_bytes()
        } else if child.is_dir() {
            tree.extend(snapshot(&child));
            vec![]
        } else {
            fs::read(&child).unwrap()
        };
        tree.insert(child, bytes);
    }
    tree
}
#[tokio::test]
async fn refuse_holder_arriving_after_backup_and_restore_missing_shared_skills_on_failure() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let home = root.join("profile");
    let data = home.join(".gemini/antigravity-cli");
    let shared = root.join("shared");
    let config = root.join("config/skills");
    create_tree(&config).unwrap();
    create_tree(&data).unwrap();
    symlink(&config, data.join("skills")).unwrap();
    let history = data.join(HISTORY);
    fs::write(&history, "keep").unwrap();
    let mut req = MergeRequest {
        router_root: root.clone(),
        profile_home: home,
        shared_app_data_dir: shared.clone(),
        backup_dir: root.join("backup"),
        operation_id: uuid::Uuid::from_u128(0x01890f2e7b4c7cc098c4000000000022),
        mode: MergeMode::Apply,
    };
    let mut held = None;
    let result = run(req.clone(), &mut |step| {
        if step == Step::Staged {
            held = Some(fs::File::open(&history)?);
        }
        Ok(())
    })
    .await;
    assert!(
        matches!(result, Err(MergeError::ActiveHolders { .. })),
        "{result:?}"
    );
    drop(held);
    assert!(!shared.exists());
    req.backup_dir = root.join("second");
    let result = run(req, &mut |step| {
        if step == Step::Verified {
            assert!(shared.join("skills").is_symlink());
            return Err(io::Error::other("injected"));
        }
        Ok(())
    })
    .await;
    assert!(
        matches!(result, Err(MergeError::RolledBack { .. })),
        "{result:?}"
    );
    assert!(!shared.exists());
    assert_eq!(fs::read_link(data.join("skills")).unwrap(), config);
    assert_eq!(fs::read(history).unwrap(), b"keep");
}
#[tokio::test]
async fn rollback_restores_empty_shared_skills_and_permissions() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let home = root.join("profile");
    let data = home.join(".gemini/antigravity-cli");
    let shared = root.join("shared");
    let skills = shared.join("skills");
    let config = root.join("config/skills");
    for dir in [&data, &skills, &config] {
        create_tree(dir).unwrap();
    }
    fs::set_permissions(&skills, fs::Permissions::from_mode(0o750)).unwrap();
    symlink(&config, data.join("skills")).unwrap();
    let req = MergeRequest {
        router_root: root.clone(),
        profile_home: home,
        shared_app_data_dir: shared,
        backup_dir: root.join("backup"),
        operation_id: uuid::Uuid::from_u128(0x01890f2e7b4c7cc098c4000000000023),
        mode: MergeMode::Apply,
    };
    let mut reached = false;
    let result = run(req, &mut |step| {
        if step == Step::Verified {
            assert_eq!(fs::read_link(&skills).unwrap(), config);
            reached = true;
            return Err(io::Error::other("injected"));
        }
        Ok(())
    })
    .await;
    assert!(
        reached && matches!(result, Err(MergeError::RolledBack { .. })),
        "{result:?}"
    );
    let restored = fs::symlink_metadata(&skills).unwrap();
    assert!(restored.is_dir());
    assert_eq!(restored.permissions().mode() & 0o7777, 0o750);
    assert!(fs::read_dir(&skills).unwrap().next().is_none());
    assert_eq!(fs::read_link(data.join("skills")).unwrap(), config);
}
#[tokio::test]
async fn rollback_restores_trees_at_each_mutation_boundary() {
    for (fault, mut remaining) in [
        (Step::Copied, 1),
        (Step::History, 1),
        (Step::Linked, 5),
        (Step::Verified, 1),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let home = root.join("home");
        let data = home.join(".gemini/antigravity-cli");
        let shared = root.join("shared");
        let chat = "01890f2e-7b4c-7cc0-98c4-000000000021";
        create_tree(&shared.join("brain").join(chat)).unwrap();
        for dir in TOPOLOGY_A_SHARED_ENTRIES
            .into_iter()
            .filter(|d| *d != HISTORY)
        {
            create_tree(&data.join(dir)).unwrap();
            fs::write(data.join(dir).join("item"), dir).unwrap();
        }
        symlink(
            shared.join("brain").join(chat),
            data.join("brain").join(chat),
        )
        .unwrap();
        fs::write(data.join(HISTORY), "new").unwrap();
        fs::write(shared.join(HISTORY), "old").unwrap();
        fs::set_permissions(shared.join(HISTORY), fs::Permissions::from_mode(0o640)).unwrap();
        fs::set_permissions(data.join("skills/item"), fs::Permissions::from_mode(0o755)).unwrap();
        let config = root.join("config/skills");
        create_tree(&config).unwrap();
        symlink(&config, shared.join("skills")).unwrap();
        let before = (snapshot(&home), snapshot(&shared));
        let req = MergeRequest {
            router_root: root.clone(),
            profile_home: home.clone(),
            shared_app_data_dir: shared.clone(),
            backup_dir: root.join("backup"),
            operation_id: chat.parse().unwrap(),
            mode: MergeMode::Apply,
        };
        let result = run(req, &mut |step| {
            if step == fault {
                remaining -= 1;
                if remaining == 0 {
                    return Err(io::Error::other("injected"));
                }
            }
            Ok(())
        })
        .await;
        assert_eq!(remaining, 0, "{result:?}");
        assert!(
            matches!(result, Err(MergeError::RolledBack { .. })),
            "{result:?}"
        );
        assert_eq!(before, (snapshot(&home), snapshot(&shared)));
        assert!(snapshot(&config).is_empty());
        assert_eq!(
            fs::metadata(shared.join(HISTORY))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o640
        );
        assert_eq!(
            fs::metadata(data.join("skills/item"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o755
        );
    }
}

#[tokio::test]
async fn rechecks_skipped_files_and_private_identity_before_discarding_source() {
    for private in [false, true] {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let home = root.join("profile");
        let data = home.join(".gemini/antigravity-cli");
        let shared = root.join("shared");
        for dir in [&data, &shared] {
            create_tree(&dir.join("brain")).unwrap();
            fs::write(dir.join("brain/same"), "original").unwrap();
        }
        let settings = data.join("settings.json");
        fs::write(&settings, "private").unwrap();
        let req = MergeRequest {
            router_root: root.clone(),
            profile_home: home,
            shared_app_data_dir: shared.clone(),
            backup_dir: root.join("backup"),
            operation_id: uuid::Uuid::from_u128(0x01890f2e7b4c7cc098c4000000000022),
            mode: MergeMode::Apply,
        };
        let result = run(req, &mut |step| {
            if step == Step::History {
                if private {
                    fs::rename(&settings, root.join("old"))?;
                    fs::write(&settings, "private")?;
                } else {
                    fs::write(shared.join("brain/same"), "changed")?;
                }
            }
            Ok(())
        })
        .await;
        assert!(
            matches!(result, Err(MergeError::RolledBack { .. })),
            "{result:?}"
        );
        assert_eq!(fs::read(data.join("brain/same")).unwrap(), b"original");
        assert!(!data.join("brain").is_symlink());
        if !private {
            assert_eq!(fs::read(shared.join("brain/same")).unwrap(), b"changed");
        }
    }
}
