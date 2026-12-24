//! The adapter refuses raw Google OAuth token extraction and its sources never read a token file.
use super::*;
use antigravity_account_adapter::AntigravityAdapterError;
use switchboard_account_contracts::{
    AdapterPortError, DoorEpoch, HarnessAccountAdapter, LaunchMode,
};

/// Words that would mean the adapter reads or forwards the official CLI's OAuth tokens.
const TOKEN_WORDS: [&str; 5] = [
    "oauth_creds",
    "refresh_token",
    "access_token",
    "id_token",
    "Authorization: Bearer",
];

fn production_sources(directory: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if path.is_dir() {
            production_sources(&path, found);
        } else if name.ends_with(".rs") && !name.ends_with("_test.rs") && name != "test_fixtures.rs"
        {
            found.push(path);
        }
    }
}

#[test]
fn no_production_source_names_an_oauth_token_file_or_field() {
    let mut sources = Vec::new();
    production_sources(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut sources,
    );
    assert!(sources.len() >= 10, "the scan must see the crate");
    for path in &sources {
        let source = std::fs::read_to_string(path).unwrap();
        for word in TOKEN_WORDS {
            assert!(!source.contains(word), "{} names {word}", path.display());
        }
    }
    let guarded =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/adapter.rs"))
            .unwrap();
    assert!(guarded.contains("Err(Error::OAuthTokenExtractionForbidden)"));
}

#[tokio::test]
async fn extraction_is_refused_and_a_token_file_never_reaches_a_launch() {
    let fixture = Fixture::new();
    let clock = manual_clock();
    let adapter = fixture.adapter(fixture.custody(), &clock, Vec::new());
    let profile = personal(1, 1);
    let home = adapter.prepare_door(&profile).await.unwrap();
    let token_file = home.app_data_dir.join("oauth_creds.json");
    let token = br#"{"access_token":"ya29.oauth-canary","refresh_token":"1//refresh-canary"}"#;
    std::fs::write(&token_file, token).unwrap();
    for profile in [personal(1, 1), commercial(2)] {
        let refused = adapter.extract_oauth_tokens_for_proxy(&profile);
        assert!(matches!(
            refused,
            Err(AntigravityAdapterError::OAuthTokenExtractionForbidden)
        ));
        assert_eq!(
            AdapterPortError::from(refused.unwrap_err()),
            AdapterPortError::NotSupported
        );
    }
    let spec = adapter
        .launch_spec_for_requester(
            &profile,
            &person(1),
            DoorEpoch::initial().next().unwrap(),
            LaunchMode::Create,
        )
        .await
        .unwrap();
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
