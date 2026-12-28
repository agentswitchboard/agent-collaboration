use super::*;
use std::os::unix::fs::symlink;

/// This is a debug build, so the home of this Mac's user is not for it, however it is reached.
#[test]
fn a_debug_build_may_change_no_home_that_leads_to_this_macs_user() {
    let owner = nix::unistd::User::from_uid(nix::unistd::getuid())
        .unwrap()
        .unwrap()
        .dir;
    let folder = tempfile::tempdir().unwrap();
    let root = owner.join(".codex-router");
    assert_eq!(may_change(&owner, &root), Err(NotThisMacsUser));
    assert_eq!(may_change(&owner, folder.path()), Err(NotThisMacsUser));
    assert_eq!(
        may_change(&owner.join("not-there"), &root),
        Err(NotThisMacsUser)
    );
    let home = folder.path().join("home");
    std::fs::create_dir(&home).unwrap();
    assert_eq!(may_change(&home, folder.path()), Ok(()));
    // A home of the test's own, but the folder of the Router that this Mac's user runs.
    let router = folder.path().join("router");
    symlink(&owner, &router).unwrap();
    for root in [
        root.clone(),
        owner.join("not-there/yet"),
        router.join(".codex-router"),
        router,
    ] {
        assert_eq!(may_change(&home, &root), Err(NotThisMacsUser), "{root:?}");
    }
    symlink(&owner, home.join(".cursor")).unwrap();
    assert_eq!(may_change(&home, folder.path()), Err(NotThisMacsUser));
    let link = folder.path().join("link");
    symlink(&owner, &link).unwrap();
    assert_eq!(may_change(&link, &root), Err(NotThisMacsUser));
}
