//! The Router checks credential-file metadata without handling OAuth token bytes.
use super::*;
use switchboard_account_contracts::{DoorEpoch, HarnessAccountAdapter, LaunchMode};

#[tokio::test]
async fn token_file_is_unchanged_and_never_reaches_a_launch() {
    let fixture = Fixture::new();
    let clock = manual_clock();
    let adapter = fixture.adapter(fixture.custody(), &clock, Vec::new());
    let profile = oauth_profile(1, 1);
    let home = adapter.prepare_door(&profile).await.unwrap();
    let token_file = home.app_data_dir.join("antigravity-oauth-token");
    let token = br#"{"access_token":"ya29.oauth-canary","refresh_token":"1//refresh-canary"}"#;
    std::fs::write(&token_file, token).unwrap();
    std::fs::set_permissions(&token_file, std::fs::Permissions::from_mode(0o600)).unwrap();
    let spec = adapter
        .launch_spec(
            &profile,
            &person(1),
            DoorEpoch::initial().next().unwrap(),
            LaunchMode::Create,
        )
        .await
        .unwrap();
    assert!(spec.acp_authenticate_params().is_none());
    let environment = spec.launch_environment(&[], &[]).unwrap();
    assert!(
        environment
            .iter()
            .all(|(_, value)| !value.contains("canary"))
    );
    assert!(
        spec.arguments
            .iter()
            .all(|argument| !argument.contains("canary"))
    );
    adapter.probe_auth(&profile).await.unwrap();
    assert!(
        fixture
            .recorded_env()
            .iter()
            .all(|(_, value)| !value.contains("canary"))
    );
    assert_eq!(std::fs::read(&token_file).unwrap(), token);
}

#[tokio::test]
async fn unsafe_oauth_files_and_mixed_profile_login_are_refused_before_launch() {
    use std::{fs, os::unix::fs::symlink};
    let fixture = Fixture::new();
    let adapter = fixture.adapter(fixture.custody(), &manual_clock(), Vec::new());
    let profile = oauth_profile(1, 1);
    let token = adapter
        .prepare_door(&profile)
        .await
        .unwrap()
        .app_data_dir
        .join("antigravity-oauth-token");
    let alias = fixture.base.join("alias");
    fs::write(&token, b"opaque").unwrap();
    fs::set_permissions(&token, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(adapter.prepare_door(&profile).await.is_err());
    fs::set_permissions(&token, fs::Permissions::from_mode(0o600)).unwrap();
    fs::hard_link(&token, &alias).unwrap();
    assert!(adapter.prepare_door(&profile).await.is_err());
    fs::remove_file(&token).unwrap();
    symlink(&alias, &token).unwrap();
    assert!(adapter.prepare_door(&profile).await.is_err());
    let key_profile = api_key_profile(2);
    let key_home = adapter.prepare_door(&key_profile).await.unwrap();
    fs::rename(
        &alias,
        key_home.app_data_dir.join("antigravity-oauth-token"),
    )
    .unwrap();
    assert!(matches!(
        adapter.prepare_door(&key_profile).await,
        Err(antigravity_account_adapter::AntigravityAdapterError::AuthMethodMismatch)
    ));
}
