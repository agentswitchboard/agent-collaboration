//! A sealed credential survives an adapter restart and fails closed when its record is damaged.
use super::*;
use switchboard_account_contracts::{
    AdapterPortError, DoorEpoch, HarnessAccountAdapter, LaunchMode,
};
use switchboard_credential_custody::{DataKeyCreation, HarnessToken};

async fn launch_token(
    fixture: &Fixture,
    custody: Arc<SealedFileCustodyBackend>,
    profile: &AccountProfile,
) -> Result<Option<String>, AdapterPortError> {
    let adapter = fixture.adapter(custody, manual_clock(), Vec::new());
    let spec = adapter
        .launch_spec(
            profile,
            &person(1),
            DoorEpoch::initial().next().unwrap(),
            LaunchMode::Create,
        )
        .await?;
    assert_eq!(spec.auth_method, profile.auth_method);
    let name = match profile.auth_method {
        HarnessAuthMethod::SetupToken => "CLAUDE_CODE_OAUTH_TOKEN",
        HarnessAuthMethod::ApiKey => "ANTHROPIC_API_KEY",
        HarnessAuthMethod::OAuth => {
            assert!(spec.override_value("CLAUDE_CODE_OAUTH_TOKEN").is_none());
            assert!(spec.override_value("ANTHROPIC_API_KEY").is_none());
            return Ok(None);
        }
    };
    Ok(spec.override_value(name).map(str::to_owned))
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
    for method in [HarnessAuthMethod::SetupToken, HarnessAuthMethod::ApiKey] {
        let fixture = Fixture::new();
        let profile = AccountProfile {
            auth_method: method,
            ..personal(1, 1)
        };
        for (index, value) in ["sk-ant-oat-first-canary", "sk-ant-oat-second-canary"]
            .into_iter()
            .enumerate()
        {
            {
                let custody = if index == 0 {
                    fixture.custody()
                } else {
                    reopen(&fixture)
                };
                let adapter = fixture.adapter(custody, manual_clock(), Vec::new());
                let token = HarnessToken::copy_from(value).unwrap();
                if method == HarnessAuthMethod::SetupToken {
                    adapter.seal_setup_token(&profile, &token).await.unwrap();
                } else {
                    adapter.seal_api_key(&profile, &token).await.unwrap();
                }
            }
            assert_eq!(
                launch_token(&fixture, reopen(&fixture), &profile)
                    .await
                    .unwrap()
                    .as_deref(),
                Some(value)
            );
        }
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
        let adapter = fixture.adapter(reopen(&fixture), manual_clock(), Vec::new());
        assert!(matches!(
            adapter.probe_auth_status(&profile).await,
            Err(claude_account_adapter::ClaudeAdapterError::Custody(_))
        ));
        let damaged = launch_token(&fixture, reopen(&fixture), &profile).await;
        assert!(
            matches!(damaged, Err(AdapterPortError::Unavailable)),
            "{damaged:?}"
        );
    }
}
