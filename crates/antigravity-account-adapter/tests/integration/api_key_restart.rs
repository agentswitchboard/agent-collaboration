//! A sealed Gemini API key survives an adapter restart and fails closed when damaged.
use super::*;
use antigravity_account_adapter::{AntigravityAdapterError, AntigravityCredentialSource};
use switchboard_account_contracts::{DoorEpoch, LaunchMode};
use switchboard_credential_custody::{
    CustodyAccountKey, DataKeyCreation, HarnessToken, SecretCustodyBackend,
};

async fn launch_key(
    fixture: &Fixture,
    custody: Arc<SealedFileCustodyBackend>,
    profile: &AccountProfile,
) -> Result<Option<String>, AntigravityAdapterError> {
    let adapter = fixture.adapter(custody, &manual_clock(), Vec::new());
    let spec = adapter
        .launch_spec_for_requester(
            profile,
            &person(1),
            DoorEpoch::initial().next().unwrap(),
            LaunchMode::Create,
        )
        .await?;
    match spec.credential_source {
        AntigravityCredentialSource::PersonalApiKey => {}
        AntigravityCredentialSource::PersonalOAuthLogin => {
            assert!(spec.override_value("GEMINI_API_KEY").is_none());
        }
        AntigravityCredentialSource::CommercialLease { .. } => panic!("personal profile"),
    }
    Ok(spec.override_value("GEMINI_API_KEY").map(str::to_owned))
}

fn reopen(fixture: &Fixture) -> Arc<SealedFileCustodyBackend> {
    Arc::new(
        SealedFileCustodyBackend::open_with_creation(
            fixture.base.join("custody"),
            2,
            DataKeyCreation::MustExist,
        )
        .unwrap(),
    )
}

#[tokio::test]
async fn sealed_keys_round_trip_rotate_and_fail_closed_across_restarts() {
    let fixture = Fixture::new();
    let profile = personal(1, 1);
    {
        let adapter = fixture.adapter(fixture.custody(), &manual_clock(), Vec::new());
        let key = HarnessToken::copy_from("AIza-first-canary").unwrap();
        adapter.seal_gemini_api_key(&profile, &key).await.unwrap();
    }
    assert_eq!(
        launch_key(&fixture, reopen(&fixture), &profile)
            .await
            .unwrap()
            .as_deref(),
        Some("AIza-first-canary")
    );
    {
        let adapter = fixture.adapter(reopen(&fixture), &manual_clock(), Vec::new());
        let key = HarnessToken::copy_from("AIza-second-canary").unwrap();
        adapter.seal_gemini_api_key(&profile, &key).await.unwrap();
    }
    assert_eq!(
        launch_key(&fixture, reopen(&fixture), &profile)
            .await
            .unwrap()
            .as_deref(),
        Some("AIza-second-canary")
    );
    assert_eq!(
        launch_key(&fixture, reopen(&fixture), &personal(2, 1))
            .await
            .unwrap(),
        None
    );
    let records: Vec<_> = std::fs::read_dir(fixture.base.join("custody"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.to_string_lossy().ends_with(".sealed.v1"))
        .collect();
    assert!(!records.is_empty());
    for record in &records {
        let mut bytes = std::fs::read(record).unwrap();
        assert!(!bytes.windows(6).any(|w| w == b"second"));
        let last = bytes.len() - 1;
        bytes[last] ^= 0x55;
        std::fs::write(record, bytes).unwrap();
    }
    let damaged = launch_key(&fixture, reopen(&fixture), &profile).await;
    assert!(
        matches!(damaged, Err(AntigravityAdapterError::Custody(_))),
        "{damaged:?}"
    );
}

#[tokio::test]
async fn a_key_record_without_its_core_data_key_fails_closed() {
    let fixture = Fixture::new();
    let profile = personal(1, 1);
    let custody = fixture.custody();
    let store = custody.store_id();
    let adapter = fixture.adapter(custody.clone(), &manual_clock(), Vec::new());
    let key = HarnessToken::copy_from("AIza-keyless-canary").unwrap();
    adapter.seal_gemini_api_key(&profile, &key).await.unwrap();
    assert!(
        custody
            .delete_secret(&CustodyAccountKey::core_data_key(store))
            .unwrap()
    );
    let missing = launch_key(&fixture, custody, &profile).await;
    assert!(
        matches!(missing, Err(AntigravityAdapterError::Custody(_))),
        "{missing:?}"
    );
}
