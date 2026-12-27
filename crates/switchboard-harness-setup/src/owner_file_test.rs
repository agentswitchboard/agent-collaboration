use super::*;
use std::{
    os::unix::fs::symlink,
    panic::{AssertUnwindSafe, catch_unwind},
};

fn write(path: &Path, text: &str) -> Result<(), FileProblem> {
    change(path, |_| Ok((Some(text.to_owned()), ())), |()| Ok(()))
}

#[test]
fn a_file_keeps_its_mode_and_a_link_stays_a_link() {
    let folder = tempfile::tempdir().unwrap();
    let (real, link) = (folder.path().join("real"), folder.path().join("link"));
    fs::write(&real, "old").unwrap();
    fs::set_permissions(&real, fs::Permissions::from_mode(0o640)).unwrap();
    symlink("real", &link).unwrap();
    write(&link, "new").unwrap();
    assert_eq!(fs::read_link(&link).unwrap(), Path::new("real"));
    assert_eq!(fs::read_to_string(&real).unwrap(), "new");
    assert_eq!(
        fs::metadata(&real).unwrap().permissions().mode() & 0o7777,
        0o640
    );
    assert_eq!(
        fs::read_dir(folder.path()).unwrap().count(),
        2,
        "nothing is left over"
    );

    let missing = folder.path().join("a/b/new");
    write(&missing, "x").unwrap();
    assert_eq!(
        fs::metadata(&missing).unwrap().permissions().mode() & 0o7777,
        0o600
    );
}

#[test]
fn what_is_not_a_text_file_of_this_user_is_left_alone() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("settings");
    let refused = |path: &Path| write(path, "new").unwrap_err();
    symlink("nowhere", &path).unwrap();
    assert_eq!(refused(&path), FileProblem::DanglingLink);
    // A file of another user, as a link can lead to one.
    fs::remove_file(&path).unwrap();
    symlink("/etc/hosts", &path).unwrap();
    assert_eq!(refused(&path), FileProblem::NotOwned);
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    assert_eq!(refused(&path), FileProblem::NotOwned);
    fs::remove_dir(&path).unwrap();
    fs::write(&path, [0xff, 0xfe]).unwrap();
    assert_eq!(refused(&path), FileProblem::NotText);
    assert_eq!(fs::read(&path).unwrap(), [0xff, 0xfe]);
}

#[test]
fn a_file_that_changes_meanwhile_is_read_again_three_times_at_most() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("settings");
    fs::write(&path, "0").unwrap();
    for (writes, ends) in [(2, true), (9, false)] {
        let mut calls = 0;
        let made = change(
            &path,
            |text| {
                calls += 1;
                let text = text.unwrap().to_owned();
                if calls <= writes {
                    // The other program writes after this read.
                    fs::write(&path, format!("{text}{calls}")).unwrap();
                }
                Ok((Some(format!("{text}+ours")), ()))
            },
            |()| Ok(()),
        );
        assert_eq!(calls, 3);
        if ends {
            assert_eq!(made, Ok(()));
            assert_eq!(
                fs::read_to_string(&path).unwrap(),
                "012+ours",
                "nothing of it is lost"
            );
        } else {
            assert_eq!(made, Err(FileProblem::KeptChanging));
            assert!(!fs::read_to_string(&path).unwrap().ends_with("ours"));
        }
    }
}

/// The new file is complete beside the old one, and the writer ends there.
#[test]
fn a_writer_that_is_killed_before_the_rename_leaves_the_old_file_whole() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("settings");
    fs::write(&path, "old").unwrap();
    let killed = catch_unwind(AssertUnwindSafe(|| {
        put(&path, Some("old"), Some("new"), || {
            assert_eq!(fs::read_to_string(&path).unwrap(), "old");
            std::panic::resume_unwind(Box::new("killed"));
        })
    }));
    assert!(killed.is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), "old");
    assert_eq!(
        fs::read_dir(folder.path()).unwrap().count(),
        2,
        "its leftover"
    );
    write(&path, "newer").unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "newer");
    assert_eq!(
        fs::read_dir(folder.path()).unwrap().count(),
        1,
        "the next one clears it"
    );
}
