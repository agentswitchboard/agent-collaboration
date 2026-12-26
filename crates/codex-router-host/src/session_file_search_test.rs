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
    for n in 0..100_000 {
        fs::File::create(dir.path().join(format!("file-{n}"))).unwrap();
    }
    let result = search(dir.path(), "f", FileFilter::Any, 100, || false);
    assert!(
        matches!(result,FileResults::Found{entries,truncated:true,stopped_by:Some(FileStop::Entries)} if entries.len()==100)
    );
}
