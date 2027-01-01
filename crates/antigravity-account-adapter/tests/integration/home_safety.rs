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
        default_data.join("oauth_creds.json"),
        br#"{"refresh_token":"default-login-canary"}"#,
    )
    .unwrap();
    std::fs::write(default_data.join("settings.json"), b"{}").unwrap();
    let before = snapshot(&fixture.default_gemini);
    let clock = manual_clock();
    let adapter = fixture.adapter(fixture.custody(), &clock, std::env::vars().collect());
    let homes = fixture.homes();
    let (first, second) = (personal(1, 1), personal(2, 1));
    let epoch = DoorEpoch::initial().next().unwrap();
    let key = HarnessToken::copy_from("AIza-first-canary").unwrap();
    adapter.seal_gemini_api_key(&first, &key).await.unwrap();
    let mut specs = Vec::new();
    for profile in [&first, &second] {
        let _guard = homes.lock_directory(profile).await.unwrap();
        adapter.probe_auth(profile).await.unwrap();
        let spec = adapter
            .launch_spec_for_requester(profile, &person(1), epoch, LaunchMode::Create)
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
        assert!(
            spec.arguments
                .windows(2)
                .any(|pair| pair[0] == "--gemini-dir"
                    && Path::new(&pair[1]) == fixture.default_gemini)
        );
        specs.push(spec);
    }
    assert_ne!(specs[0].profile_home, specs[1].profile_home);
    assert_eq!(
        specs[0].override_value("GEMINI_API_KEY"),
        Some("AIza-first-canary")
    );
    assert_eq!(specs[1].override_value("GEMINI_API_KEY"), None);
    for spec in &specs {
        let settings = spec
            .profile_home
            .join(".gemini/antigravity-cli/settings.json");
        assert!(
            std::fs::read_to_string(settings)
                .unwrap()
                .contains("read_url(*)")
        );
    }
    assert_eq!(snapshot(&fixture.default_gemini), before);
    let mut default_profile = first.clone();
    default_profile.home = ProfileHomeKind::DefaultHome;
    assert!(adapter.probe_auth(&default_profile).await.is_err());
    assert!(
        adapter
            .seal_gemini_api_key(&default_profile, &key)
            .await
            .is_err()
    );
    assert!(homes.lock_directory(&default_profile).await.is_err());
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
