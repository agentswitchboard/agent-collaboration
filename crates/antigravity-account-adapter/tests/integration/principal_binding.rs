use super::*;
use std::{
    fs,
    os::unix::fs::{MetadataExt, symlink},
};
use switchboard_account_contracts::{AuthProbeResult, HarnessAccountAdapter};

#[tokio::test]
async fn principal_survives_restart_outside_the_cli_home_on_a_0755_router_root() {
    let f = Fixture::new();
    fs::set_permissions(&f.root, fs::Permissions::from_mode(0o755)).unwrap();
    let profile = personal(1, 1);
    let clock = manual_clock();
    fs::write(f.base.join("signed-in"), "").unwrap();
    let first = f.adapter(f.custody(), &clock, vec![]);
    let AuthProbeResult::Authenticated {
        local_digest: expected,
        ..
    } = first.probe_auth(&profile).await.unwrap()
    else {
        panic!("first probe")
    };
    drop(first);
    let next = f.adapter(f.custody(), &clock, vec![]);
    f.script("agy", "echo 'Signed in as different (Google OAuth)'");
    assert!(
        matches!(next.probe_auth(&profile).await.unwrap(), AuthProbeResult::PrincipalMismatch{expected:bound,observed} if bound==expected && observed!=expected)
    );
    let directory = f
        .root
        .join("harness-principal-bindings/antigravity")
        .join(String::from(profile.profile_id));
    for ancestor in directory.ancestors().take(3) {
        assert_eq!(fs::metadata(ancestor).unwrap().mode() & 0o7777, 0o700);
    }
    let binding = directory.join(".switchboard-principal.sealed.v1");
    let meta = fs::symlink_metadata(&binding).unwrap();
    assert_eq!(meta.mode() & 0o7777, 0o600);
    assert_eq!(meta.nlink(), 1);
    let bytes = fs::read(&binding).unwrap();
    assert!(!String::from_utf8_lossy(&bytes).contains("alice"));
    let alias = directory.join("alias");
    fs::hard_link(&binding, &alias).unwrap();
    assert!(next.probe_auth(&profile).await.is_err());
    fs::remove_file(&alias).unwrap();
    fs::write(&binding, b"corrupt").unwrap();
    assert!(next.probe_auth(&profile).await.is_err());
    fs::rename(&binding, &alias).unwrap();
    fs::write(&alias, bytes).unwrap();
    symlink(&alias, &binding).unwrap();
    assert!(next.probe_auth(&profile).await.is_err());
}
