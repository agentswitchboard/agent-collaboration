//! The default `~/.gemini` stays untouched while two isolated profiles prepare, lock and launch.
use super::*;
use switchboard_account_contracts::{
    AccountDirectoryLockPort, DoorEpoch, HarnessAccountAdapter, LaunchMode,
};
use switchboard_credential_custody::HarnessToken;

fn snapshot(dir: &Path) -> Vec<(PathBuf, Vec<u8>, std::time::SystemTime)> {
    let mut entries = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let meta = std::fs::symlink_metadata(&path).unwrap();
        if meta.is_dir() {
            entries.extend(snapshot(&path));
        } else {
            entries.push((
                path.clone(),
                std::fs::read(&path).unwrap(),
                meta.modified().unwrap(),
            ));
        }
    }
    entries.sort();
    entries
}

#[tokio::test]
async fn two_profiles_never_touch_the_default_home_or_each_other() {
    let fixture = Fixture::new();
    let default_data = fixture.default_gemini.join("antigravity-cli");
    std::fs::create_dir_all(&default_data).unwrap();
    std::fs::write(
        default_data.join("antigravity-oauth-token"),
        br#"{"refresh_token":"default-login-canary"}"#,
    )
    .unwrap();
    std::fs::write(default_data.join("settings.json"), b"{}").unwrap();
    let before = snapshot(&fixture.default_gemini);
    let clock = manual_clock();
    let adapter = fixture.adapter(fixture.custody(), &clock, Vec::new());
    let homes = fixture.homes();
    let (first, second) = (api_key_profile(1), oauth_profile(2, 1));
    let epoch = DoorEpoch::initial().next().unwrap();
    let key = HarnessToken::copy_from("AIza-first-canary").unwrap();
    adapter.seal_gemini_api_key(&first, &key).await.unwrap();
    let mut specs = Vec::new();
    for profile in [&first, &second] {
        let guard = homes.lock_directory(profile).await.unwrap();
        assert!(matches!(
            homes.sync_profile(profile),
            Err(antigravity_account_adapter::AntigravityAdapterError::DirectoryLockBusy)
        ));
        assert!(
            !homes
                .home_paths(profile)
                .unwrap()
                .gemini_dir
                .join("config/.migrated")
                .exists()
        );
        let paths = homes.home_paths(profile).unwrap();
        assert!(!paths.home.join(".probe-home").exists());
        assert!(!paths.gemini_dir.join("antigravity-cli").is_symlink());
        drop(guard);
        adapter.probe_auth(profile).await.unwrap();
        let spec = adapter
            .launch_spec(profile, &person(1), epoch, LaunchMode::Create)
            .await
            .unwrap();
        assert!(
            spec.profile_home
                .starts_with(fixture.root.join("accounts/antigravity"))
        );
        assert!(!spec.profile_home.starts_with(&fixture.default_gemini));
        assert!(
            spec.read_only_skill_roots
                .iter()
                .all(|r| r.starts_with(&spec.profile_home))
        );
        assert_eq!(
            Path::new(&spec.arguments[2]),
            spec.profile_home.join("gemini")
        );
        assert_eq!(spec.arguments[4], "app-data");
        let ambient = vec![("HOME".to_owned(), fixture.base.to_str().unwrap().to_owned())];
        let acp = spec.launch_environment(&[], &ambient).unwrap();
        assert!(acp.contains(&ambient[0]));
        assert!(fixture.recorded_env().contains(&(
            "HOME".into(),
            paths.home.join(".probe-home").to_str().unwrap().to_owned()
        )));
        assert_eq!(
            paths
                .home
                .join(".probe-home/.gemini/antigravity-cli")
                .canonicalize()
                .unwrap(),
            paths.app_data_dir
        );
        specs.push(spec);
    }
    assert_ne!(specs[0].profile_home, specs[1].profile_home);
    let params = serde_json::to_value(specs[0].acp_authenticate_params().unwrap()).unwrap();
    assert_eq!(params["_meta"]["apiKey"], "AIza-first-canary");
    assert!(specs[1].acp_authenticate_params().is_none());
    for spec in &specs {
        let settings = spec.profile_home.join("gemini/app-data/settings.json");
        assert!(
            std::fs::read_to_string(settings)
                .unwrap()
                .contains("read_url(*)")
        );
    }
    assert_eq!(snapshot(&fixture.default_gemini), before);
}

#[test]
fn a_router_root_inside_the_default_gemini_directory_is_refused() {
    let fixture = Fixture::new();
    let nested = fixture.default_gemini.join("router");
    assert!(
        AntigravityHomeManager::for_router_root(&nested, fixture.default_gemini.clone()).is_err()
    );
    assert!(!fixture.default_gemini.exists());
}
