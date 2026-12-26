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
    let clock = manual_clock();
    let adapter = fixture.adapter(fixture.custody(), clock.clone(), Vec::new());
    let homes = fixture.homes();
    let (first, second) = (
        AccountProfile {
            auth_method: HarnessAuthMethod::SetupToken,
            ..personal(1, 1)
        },
        personal(2, 1),
    );
    let epoch = DoorEpoch::initial().next().unwrap();
    let token = HarnessToken::copy_from("sk-ant-oat-first-canary").unwrap();
    adapter.seal_setup_token(&first, &token).await.unwrap();
    let mut dirs = Vec::new();
    for profile in [&first, &second] {
        let guard = homes.lock_directory(profile).await.unwrap();
        let waiting = Arc::new(tokio::sync::Notify::new());
        let prepare = switchboard_account_profile_lock::ProfileLocks::observe_contention(
            waiting.clone(),
            switchboard_account_contracts::WaitEnd::UntilFree,
            adapter.prepare_door(profile),
        );
        tokio::pin!(prepare);
        tokio::select! {
            biased;
            _ = &mut prepare => panic!("door preparation finished while the directory was locked"),
            () = waiting.notified() => {}
        }
        drop(guard);
        clock.advance(Duration::from_millis(100)).unwrap();
        assert_eq!(prepare.await.unwrap().profile_id, profile.profile_id);
        adapter.probe_auth(profile).await.unwrap();
        let spec = adapter
            .launch_spec(profile, &person(1), epoch, LaunchMode::Create)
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
}

#[test]
fn only_an_owned_private_single_link_login_file_is_accepted() {
    use std::os::unix::fs::symlink;
    let fixture = Fixture::new();
    let homes = fixture.homes();
    let profile = personal(1, 1);
    let home = homes.prepare_profile_home(&profile).unwrap();
    let path = home.config_dir.join(".credentials.json");
    std::fs::write(&path, b"fixture").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(homes.prepare_profile_home(&profile).is_err());
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    homes.prepare_profile_home(&profile).unwrap();
    let other = fixture.base.join("other");
    std::fs::hard_link(&path, &other).unwrap();
    assert!(homes.prepare_profile_home(&profile).is_err());
    std::fs::remove_file(&path).unwrap();
    symlink(&other, &path).unwrap();
    assert!(homes.prepare_profile_home(&profile).is_err());
    assert_eq!(std::fs::read(&other).unwrap(), b"fixture");
}

#[test]
fn a_router_root_inside_the_default_home_is_refused() {
    let fixture = Fixture::new();
    let nested = fixture.default_home.join("router");
    assert!(ClaudeHomeManager::for_router_root(&nested, fixture.default_home.clone()).is_err());
    assert!(!fixture.default_home.exists());
}
