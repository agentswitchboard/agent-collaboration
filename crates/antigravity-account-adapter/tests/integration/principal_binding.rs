use super::*;
use std::fs;
use switchboard_account_contracts::{AuthProbeResult, HarnessAccountAdapter};

#[tokio::test]
async fn restarted_adapter_compares_the_principal_supplied_by_the_profile_store() {
    let f = Fixture::new();
    fs::set_permissions(&f.root, fs::Permissions::from_mode(0o755)).unwrap();
    let mut profile = oauth_profile(1, 1);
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
    profile.local_principal_digest = Some(expected.clone());
    drop(first);
    let next = f.adapter(f.custody(), &clock, vec![]);
    f.script("agy", "echo 'Signed in as different (Google OAuth)'");
    assert!(
        matches!(next.probe_auth(&profile).await.unwrap(), AuthProbeResult::PrincipalMismatch{expected:bound,observed} if bound==expected && observed!=expected)
    );
    assert!(!f.root.join("harness-principal-bindings").exists());
}
