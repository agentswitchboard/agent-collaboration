use super::*;
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
};

fn unsafe_lock(folder: &File) -> bool {
    matches!(
        try_lock_profile_folder(folder),
        Err(ProfileLockFileError::Unsafe)
    )
}

#[test]
fn one_holder_at_a_time_and_only_a_private_file_is_locked() {
    let root = tempfile::tempdir().unwrap();
    let folder = File::open(root.path()).unwrap();
    let path = root.path().join("profile.lock");
    let first = try_lock_profile_folder(&folder).unwrap();
    assert_eq!(path.metadata().unwrap().mode() & 0o7777, 0o600);
    assert!(matches!(
        try_lock_profile_folder(&folder),
        Err(ProfileLockFileError::Busy)
    ));
    drop(first);
    drop(try_lock_profile_folder(&folder).unwrap());

    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(unsafe_lock(&folder), "readable by others");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    fs::hard_link(&path, root.path().join("second")).unwrap();
    assert!(unsafe_lock(&folder), "two names");
    fs::remove_file(&path).unwrap();
    symlink("elsewhere", &path).unwrap();
    assert!(unsafe_lock(&folder), "a link");
    assert!(!root.path().join("elsewhere").exists());
}
