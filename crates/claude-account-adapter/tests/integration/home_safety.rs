//! The default `~/.claude` stays untouched while two isolated profiles prepare, lock and launch.
use super::*;
use switchboard_account_contracts::{
    AccountDirectoryLockPort, DoorEpoch, HarnessAccountAdapter, LaunchMode,
};
use switchboard_credential_custody::HarnessToken;

fn snapshot(dir: &Path) -> Vec<(PathBuf, Vec<u8>, std::time::SystemTime)> {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| {
            let path = entry.unwrap().path();
            let meta = std::fs::symlink_metadata(&path).unwrap();
            (
                path.clone(),
                std::fs::read(&path).unwrap(),
                meta.modified().unwrap(),
            )
        })
        .collect();
    entries.sort();
    entries
}

#[tokio::test]
async fn two_profiles_never_touch_the_default_home_or_each_other() {
    let fixture = Fixture::new();
    std::fs::create_dir(&fixture.default_home).unwrap();
    std::fs::write(
        fixture.default_home.join(".credentials.json"),
        b"default-login-canary",
    )
    .unwrap();
    std::fs::write(fixture.default_home.join("settings.json"), b"{}").unwrap();
    let before = snapshot(&fixture.default_home);
    let adapter = fixture.adapter(
        fixture.custody(),
        manual_clock(),
        std::env::vars().collect(),
    );
    let homes = fixture.homes();
    let (first, second) = (personal(1, 1), personal(2, 1));
    let epoch = DoorEpoch::initial().next().unwrap();
    let token = HarnessToken::copy_from("sk-ant-oat-first-canary").unwrap();
    adapter.seal_setup_token(&first, &token).await.unwrap();
    let mut dirs = Vec::new();
    for profile in [&first, &second] {
        let _guard = homes.lock_directory(profile).await.unwrap();
        adapter.probe_auth(profile).await.unwrap();
        let spec = adapter
            .launch_spec_for_requester(profile, &person(1), epoch, LaunchMode::Create)
            .await
            .unwrap();
        assert!(
            spec.config_dir
                .starts_with(fixture.root.join("accounts/claude"))
        );
        assert!(!spec.config_dir.starts_with(&fixture.default_home));
        assert!(
            spec.read_only_skill_roots
                .iter()
                .all(|r| r.starts_with(&spec.config_dir))
        );
        dirs.push(spec);
    }
    assert_ne!(dirs[0].config_dir, dirs[1].config_dir);
    assert_eq!(
        dirs[0].override_value("CLAUDE_CODE_OAUTH_TOKEN"),
        Some("sk-ant-oat-first-canary")
    );
    assert_eq!(dirs[1].override_value("CLAUDE_CODE_OAUTH_TOKEN"), None);
    assert_eq!(snapshot(&fixture.default_home), before);
    let mut default_profile = first.clone();
    default_profile.home = ProfileHomeKind::DefaultHome;
    assert!(adapter.probe_auth(&default_profile).await.is_err());
    assert!(
        adapter
            .seal_setup_token(&default_profile, &token)
            .await
            .is_err()
    );
    assert!(homes.lock_directory(&default_profile).await.is_err());
    assert_eq!(snapshot(&fixture.default_home), before);
}

#[test]
fn a_router_root_inside_the_default_home_is_refused() {
    let fixture = Fixture::new();
    let nested = fixture.default_home.join("router");
    assert!(ClaudeHomeManager::for_router_root(&nested, fixture.default_home.clone()).is_err());
    assert!(!fixture.default_home.exists());
}
