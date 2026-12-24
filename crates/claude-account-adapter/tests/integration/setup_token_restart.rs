//! A sealed setup token survives an adapter restart and fails closed when its record is damaged.
use super::*;
use claude_account_adapter::{ClaudeAdapterError, ClaudeCredentialSource};
use switchboard_account_contracts::{DoorEpoch, LaunchMode};
use switchboard_credential_custody::{DataKeyCreation, HarnessToken};

async fn launch_token(
    fixture: &Fixture,
    custody: Arc<SealedFileCustodyBackend>,
    profile: &AccountProfile,
) -> Result<Option<String>, ClaudeAdapterError> {
    let adapter = fixture.adapter(custody, manual_clock(), Vec::new());
    let spec = adapter
        .launch_spec_for_requester(
            profile,
            &person(1),
            DoorEpoch::initial().next().unwrap(),
            LaunchMode::Create,
        )
        .await?;
    match spec.credential_source {
        ClaudeCredentialSource::PersonalSetupToken => {}
        ClaudeCredentialSource::PersonalLogin => {
            assert!(spec.override_value("CLAUDE_CODE_OAUTH_TOKEN").is_none())
        }
        ClaudeCredentialSource::CommercialLease { .. } => panic!("personal profile"),
    }
    Ok(spec
        .override_value("CLAUDE_CODE_OAUTH_TOKEN")
        .map(str::to_owned))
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
async fn sealed_tokens_round_trip_rotate_and_fail_closed_across_restarts() {
    let fixture = Fixture::new();
    let profile = personal(1, 1);
    {
        let adapter = fixture.adapter(fixture.custody(), manual_clock(), Vec::new());
        let token = HarnessToken::copy_from("sk-ant-oat-first-canary").unwrap();
        adapter.seal_setup_token(&profile, &token).await.unwrap();
    }
    assert_eq!(
        launch_token(&fixture, reopen(&fixture), &profile)
            .await
            .unwrap()
            .as_deref(),
        Some("sk-ant-oat-first-canary")
    );
    {
        let adapter = fixture.adapter(reopen(&fixture), manual_clock(), Vec::new());
        let token = HarnessToken::copy_from("sk-ant-oat-second-canary").unwrap();
        adapter.seal_setup_token(&profile, &token).await.unwrap();
    }
    assert_eq!(
        launch_token(&fixture, reopen(&fixture), &profile)
            .await
            .unwrap()
            .as_deref(),
        Some("sk-ant-oat-second-canary")
    );
    assert_eq!(
        launch_token(&fixture, reopen(&fixture), &personal(2, 1))
            .await
            .unwrap(),
        None
    );
    let custody_dir = fixture.base.join("custody");
    let records: Vec<_> = std::fs::read_dir(&custody_dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.to_string_lossy().ends_with(".sealed.v1"))
        .collect();
    assert!(!records.is_empty());
    for record in &records {
        assert!(
            !std::fs::read(record)
                .unwrap()
                .windows(6)
                .any(|w| w == b"second")
        );
        let mut bytes = std::fs::read(record).unwrap();
        let last = bytes.len() - 1;
        bytes[last] ^= 0x55;
        std::fs::write(record, bytes).unwrap();
    }
    let damaged = launch_token(&fixture, reopen(&fixture), &profile).await;
    assert!(
        matches!(damaged, Err(ClaudeAdapterError::Custody(_))),
        "{damaged:?}"
    );
}
