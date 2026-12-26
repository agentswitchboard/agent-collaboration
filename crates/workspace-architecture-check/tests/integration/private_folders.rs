//! One crate decides what a private folder is. An adapter that owns account folders
//! creates and opens them through it, and keeps no copy of the rule.
use std::{fs, path::Path};

pub(super) fn assert_uses_the_shared_private_folders(adapter: &str) {
    let shared = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../crates/switchboard-credential-custody/src");
    let shared = fs::read_to_string(shared.join("private_directory.rs")).unwrap();
    for rule in ["mkdirat", "0o700", "NOFOLLOW"] {
        assert!(shared.contains(rule), "the shared rule lost {rule}");
    }
    assert!(adapter.contains("open_private_child(") && adapter.contains("MissingFolder::Create"));
    for copy in ["DirBuilder", "mkdirat", "0o700"] {
        assert!(
            !adapter.contains(copy),
            "the adapter keeps its own copy of the folder rule: {copy}"
        );
    }
}
