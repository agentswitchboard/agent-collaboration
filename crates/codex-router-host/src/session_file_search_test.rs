use super::*;
use std::os::unix::{ffi::OsStringExt, fs::symlink};
#[test]
fn search_respects_ignore_files_names_links_depth_and_order() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("folder");
    fs::create_dir_all(root.join("src")).unwrap();
    fs::create_dir_all(root.join(".git")).unwrap();
    fs::write(root.join(".gitignore"), "hidden*\n").unwrap();
    for name in [
        "src/ab",
        "src/hidden-ab",
        "ab",
        "bad:ab",
        "bad\\ab",
        "bad\nab",
        ".git/ab",
    ] {
        fs::write(root.join(name), "").unwrap();
    }
    let invalid = root.join(std::ffi::OsString::from_vec(vec![255, b'a', b'b']));
    assert_eq!(visible_entry(&root, &invalid), None);
    #[cfg(target_os = "linux")]
    fs::write(&invalid, "").unwrap();
    fs::write(dir.path().join("outside-ab"), "").unwrap();
    symlink(dir.path(), root.join("link")).unwrap();
    symlink(root.join("loop"), root.join("loop")).unwrap();
    let found = |q: &str, kind, limit| {
        let FileResults::Found {
            entries, truncated, ..
        } = search(&root, q, kind, limit, || false)
        else {
            panic!("missing")
        };
        (
            entries.into_iter().map(|e| e.path).collect::<Vec<_>>(),
            truncated,
        )
    };
    assert_eq!(
        found("AB", FileFilter::File, 10),
        (vec!["ab".to_owned(), "src/ab".to_owned()], false)
    );
    assert_eq!(
        found("ab", FileFilter::Any, 1),
        (vec!["ab".to_owned()], true)
    );
    assert_eq!(found("", FileFilter::Directory, 100).0, ["src"]);
    assert_eq!(found("l", FileFilter::File, 10).0, ["link", "loop"]);
    let deep = root.join("dir/".repeat(32));
    fs::create_dir_all(&deep).unwrap();
    fs::write(deep.join("beyond"), "").unwrap();
    assert_eq!(found("beyond", FileFilter::File, 10), (Vec::new(), true));
    assert!(matches!(
        search(&root, "ab", FileFilter::Any, 10, || true),
        FileResults::Found {
            stopped_by: Some(FileStop::Time),
            ..
        }
    ));
    assert!(matches!(
        search(&root.join("missing"), "", FileFilter::Any, 10, || false),
        FileResults::Refused { .. }
    ));
}
#[test]
fn search_stops_at_fifty_thousand_entries() {
    let dir = tempfile::tempdir().unwrap();
    let branch = dir.path().join("deep/branch");
    fs::create_dir_all(&branch).unwrap();
    for n in 0..100_000 {
        fs::File::create(branch.join(format!("file-{n}"))).unwrap();
    }
    fs::write(dir.path().join("first"), "top level").unwrap();
    let result = search(dir.path(), "f", FileFilter::Any, 100, || false);
    assert!(
        matches!(result,FileResults::Found{entries,truncated:true,stopped_by:Some(FileStop::Entries)} if entries.len()==100 && entries.iter().any(|e|e.path=="first"))
    );
}

#[test]
fn nested_folder_inherits_repo_rules_and_siblings_keep_private_overrides() {
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join(".gitignore"), "above.txt\n").unwrap();
    let repo = outside.path().join("repo");
    let project = repo.join("packages/app");
    for branch in ["one", "two"] {
        let folder = project.join(branch);
        fs::create_dir_all(&folder).unwrap();
        for name in ["local.txt", "global.txt", "middle.txt", "other.txt"] {
            fs::write(folder.join(name), "").unwrap();
        }
    }
    fs::write(repo.join(".git"), "gitdir: elsewhere").unwrap();
    fs::write(
        repo.join(".gitignore"),
        "/packages/app/**/global.txt\nother.txt\n",
    )
    .unwrap();
    fs::write(repo.join("packages/.gitignore"), "middle.txt\n").unwrap();
    fs::write(project.join("one/.gitignore"), "local.txt\n!other.txt\n").unwrap();
    fs::write(project.join("above.txt"), "").unwrap();
    let FileResults::Found {
        entries,
        truncated: false,
        ..
    } = search(&project, "txt", FileFilter::File, 100, || false)
    else {
        panic!("complete walk")
    };
    let names = entries.iter().map(|e| e.path.as_str()).collect::<Vec<_>>();
    assert_eq!(names, ["above.txt", "one/other.txt", "two/local.txt"]);
}

#[tokio::test]
async fn walk_returns_the_top_level_at_300_ms_before_the_hang_timeout() {
    let dir = tempfile::tempdir().unwrap();
    // Whatever order read_dir returns, a depth-first traversal would enter at
    // least one of these nonempty branches before finishing the first level.
    for branch in ["one", "two"] {
        let folder = dir.path().join(branch);
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("file"), "").unwrap();
    }
    fs::write(dir.path().join("front"), "").unwrap();
    let clock = Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let worker_clock = clock.clone();
    let polls = std::sync::atomic::AtomicUsize::new(0);
    let result = search_on_worker(
        clock,
        dir.path().display().to_string(),
        "f".into(),
        FileFilter::File,
        10,
        move || {
            // One folder check and three child checks, then the next folder.
            if polls.fetch_add(1, Ordering::Relaxed) == 4 {
                worker_clock.advance(Duration::from_millis(300)).unwrap();
            }
            false
        },
    )
    .await;
    assert_eq!(
        result,
        Some(FileResults::Found {
            entries: vec![FileEntry {
                path: "front".into(),
                kind: FileKind::File
            }],
            truncated: true,
            stopped_by: Some(FileStop::Time)
        })
    );
}
