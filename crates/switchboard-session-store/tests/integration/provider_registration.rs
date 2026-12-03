use collaboration_protocol::{ProviderIdentity, ProviderRequestedPolicy, RouterAccess, SessionRef};
use fleet_identity_protocol::{
    EndedSessionCause, HarnessKind, SessionKind, SessionSettlement, SessionTime,
};
use serde_json::json;
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use std::fs;
use switchboard_session_store::{
    ProviderOperationStore, ProviderOperationStoreError, ProviderRegistrationAttachment,
    ProviderRegistrationCreator, ProviderRegistrationLaunch, ProviderRegistrationState,
    ProviderSessionBinding, ProviderSessionEnding, ProviderSessionRecord,
    ProviderSessionResumeInputs,
};

type TestResult<Value = ()> = Result<Value, Box<dyn std::error::Error>>;

const SERVICE_ID: &str = "019abcde-f001-7a23-8b45-6789abcdef20";
const CENTRAL_ID: &str = "019abcde-f001-7a23-8b45-6789abcdef25";

/// Oracle for durable state. The oracle only tracks whether the local row
/// was won, and which transition committed. It never reads the store's tags.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ExpectedRow {
    Missing,
    Provisional,
    Visible,
    Final,
}

#[derive(Clone, Copy, Debug)]
enum StoreAction {
    Launch,
    Save,
    Settle,
    Reopen,
    StaleSave,
}

#[hegel::test(test_cases = 50)]
fn generated_store_histories_preserve_one_winner_and_terminal_visibility(case: hegel::TestCase) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("provider.sqlite");
        let mut store = ProviderOperationStore::open(&path).await.unwrap();
        let original = record("claude-local", "generated-conversation").unwrap();
        let attachment = attachment().unwrap();
        let launch = launch(HarnessKind::Claude);
        let binding =
            ProviderSessionBinding::new(CENTRAL_ID.parse().unwrap(), vec![11, 29, 47]).unwrap();
        let ending = ProviderSessionEnding::Settled {
            central_session_id: binding.central_session_id.clone(),
            settlement: SessionSettlement::Ended {
                cause: EndedSessionCause::GivenUp {},
                time: "2026-12-03T11:30:00.000Z".to_owned().try_into().unwrap(),
            },
        };
        let mut other_enrollment = attachment.clone();
        other_enrollment.enrollment_id = "019abcde-f001-7a23-8b45-6789abcdef66"
            .to_owned()
            .try_into()
            .unwrap();
        let mut model = ExpectedRow::Missing;
        let steps = case.draw(
            hegel::generators::integers::<u8>()
                .min_value(6)
                .max_value(24),
        );
        for step in 1..=steps {
            let action = match case.draw(hegel::generators::integers::<u8>().max_value(4)) {
                0 => StoreAction::Launch,
                1 => StoreAction::Save,
                2 => StoreAction::Settle,
                3 => StoreAction::Reopen,
                _ => StoreAction::StaleSave,
            };
            let now = i64::from(step) + 10;
            match action {
                StoreAction::Launch => {
                    let result = store
                        .record_provider_launch(&original, &attachment, &launch)
                        .await;
                    if model == ExpectedRow::Missing {
                        result.unwrap();
                        model = ExpectedRow::Provisional;
                    } else {
                        assert!(matches!(
                            result,
                            Err(ProviderOperationStoreError::SessionIdCollision)
                        ));
                    }
                }
                StoreAction::Save => {
                    let result = store
                        .save_provider_registration(&original.target, &attachment, &binding, now)
                        .await;
                    if model == ExpectedRow::Provisional {
                        result.unwrap();
                        model = ExpectedRow::Visible;
                    } else {
                        assert!(matches!(
                            result,
                            Err(ProviderOperationStoreError::TransitionConflict)
                        ));
                    }
                }
                StoreAction::Settle => {
                    let settled = store
                        .settle_provider_registration(&original.target, &attachment, &ending, now)
                        .await
                        .unwrap();
                    assert_eq!(
                        settled,
                        matches!(model, ExpectedRow::Provisional | ExpectedRow::Visible)
                    );
                    if settled {
                        model = ExpectedRow::Final;
                    }
                }
                StoreAction::Reopen => {
                    store.close().await.unwrap();
                    store = ProviderOperationStore::open(&path).await.unwrap();
                }
                StoreAction::StaleSave => {
                    assert!(matches!(
                        store
                            .save_provider_registration(
                                &original.target,
                                &other_enrollment,
                                &binding,
                                now
                            )
                            .await,
                        Err(ProviderOperationStoreError::TransitionConflict)
                    ));
                }
            }
            assert_eq!(
                store
                    .session_record(&original.target)
                    .await
                    .unwrap()
                    .is_some(),
                model == ExpectedRow::Visible
            );
            let durable = store
                .provider_registration_state(&original.target)
                .await
                .unwrap();
            match model {
                ExpectedRow::Missing => assert_eq!(durable, None),
                ExpectedRow::Provisional => assert_eq!(
                    durable,
                    Some(ProviderRegistrationState::Launched {
                        attachment: attachment.clone(),
                        launch: launch.clone()
                    })
                ),
                ExpectedRow::Visible => assert_eq!(
                    durable,
                    Some(ProviderRegistrationState::Registered {
                        attachment: attachment.clone(),
                        binding: binding.clone()
                    })
                ),
                ExpectedRow::Final => assert_eq!(
                    durable,
                    Some(ProviderRegistrationState::Ended {
                        attachment: attachment.clone(),
                        ending: ending.clone()
                    })
                ),
            }
        }
        store.close().await.unwrap();
    });
}

fn record(endpoint: &str, agent_session_id: &str) -> TestResult<ProviderSessionRecord> {
    let target: SessionRef = serde_json::from_value(json!({
        "endpoint": { "endpointId": endpoint, "serviceId": SERVICE_ID },
        "sessionId": agent_session_id,
    }))?;
    let authority: ProviderIdentity = serde_json::from_value(json!({"humanId": "fixture-owner"}))?;
    Ok(ProviderSessionRecord {
        target,
        working_directory: "/fixture/project".to_owned().try_into()?,
        requested_policy: ProviderRequestedPolicy {
            access: RouterAccess::WriteRestricted,
        },
        created_by: authority.clone(),
        approver: authority,
        updated_at_ms: 10,
        resume: ProviderSessionResumeInputs::default(),
    })
}

fn attachment() -> TestResult<ProviderRegistrationAttachment> {
    Ok(ProviderRegistrationAttachment {
        machine_id: "019abcde-f001-7a23-8b45-6789abcdef21".parse()?,
        organization_id: "019abcde-f001-7a23-8b45-6789abcdef22"
            .to_owned()
            .try_into()?,
        enrollment_id: "019abcde-f001-7a23-8b45-6789abcdef23"
            .to_owned()
            .try_into()?,
        workspace_id: "019abcde-f001-7a23-8b45-6789abcdef24".parse()?,
    })
}

fn launch(agent_program: HarnessKind) -> ProviderRegistrationLaunch {
    ProviderRegistrationLaunch {
        agent_program,
        session_kind: SessionKind::Ordinary {},
        creator: ProviderRegistrationCreator::RouterOperator,
    }
}

#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "A mismatched durable state is a test failure."
)]
async fn registration_reopens_each_phase_and_settles_once() -> TestResult {
    let root = tempfile::tempdir()?;
    let path = root.path().join("provider-operations.sqlite");
    let mut store = ProviderOperationStore::open(&path).await?;
    let original = record("claude-local", "managed-conversation")?;
    let attachment = attachment()?;
    let launch = launch(HarnessKind::Claude);
    let custody = MemoryDataKeyCustody::holding(PooledCredentialDataKey::from_bytes([0x53; 32]));
    let sealer = SessionSecretSealer::load(&custody).await?;
    let secret = SessionSecret::copy_from("del16-storage-plaintext-canary-7f5536c5")
        .ok_or("nonempty canary")?;
    let agent_session_id = String::from(original.target.session_id.clone());
    let secret_context = SessionSecretContext::new(
        attachment.machine_id.as_str(),
        attachment.enrollment_id.as_str(),
        &agent_session_id,
        CENTRAL_ID,
    )?;
    let binding =
        ProviderSessionBinding::new(CENTRAL_ID.parse()?, sealer.seal(&secret_context, &secret)?)?;

    store
        .record_provider_launch(&original, &attachment, &launch)
        .await?;
    store.close().await?;
    let mut store = ProviderOperationStore::open(&path).await?;
    assert_eq!(
        store.provider_registration_state(&original.target).await?,
        Some(ProviderRegistrationState::Launched {
            attachment: attachment.clone(),
            launch
        })
    );
    assert_eq!(store.session_record(&original.target).await?, None);
    assert!(
        store
            .list_sessions(&original.target.endpoint)
            .await?
            .is_empty()
    );

    let mut wrong_enrollment = attachment.clone();
    wrong_enrollment.enrollment_id = "019abcde-f001-7a23-8b45-6789abcdef26"
        .to_owned()
        .try_into()?;
    assert!(matches!(
        store
            .save_provider_registration(&original.target, &wrong_enrollment, &binding, 12)
            .await,
        Err(ProviderOperationStoreError::TransitionConflict)
    ));
    store
        .save_provider_registration(&original.target, &attachment, &binding, 20)
        .await?;
    let wal_path = root.path().join("provider-operations.sqlite-wal");
    for file in [&path, &wal_path] {
        assert!(
            !fs::read(file)?
                .windows(secret.expose_secret().len())
                .any(|window| window == secret.expose_secret().as_bytes())
        );
    }
    store.close().await?;
    let mut store = ProviderOperationStore::open(&path).await?;
    let Some(ProviderRegistrationState::Registered {
        attachment: reopened_attachment,
        binding: reopened_binding,
    }) = store.provider_registration_state(&original.target).await?
    else {
        return Err("registered row missing on reopen".into());
    };
    assert_eq!(reopened_attachment, attachment);
    assert_eq!(reopened_binding, binding);
    assert_eq!(
        sealer
            .open(&secret_context, reopened_binding.sealed_secret())?
            .expose_secret(),
        secret.expose_secret()
    );
    assert!(
        !fs::read(&path)?
            .windows(secret.expose_secret().len())
            .any(|window| window == secret.expose_secret().as_bytes())
    );
    let mut expected_record = original.clone();
    expected_record.updated_at_ms = 20;
    assert_eq!(
        store.session_record(&original.target).await?,
        Some(expected_record)
    );

    let ending = ProviderSessionEnding::Settled {
        central_session_id: binding.central_session_id.clone(),
        settlement: SessionSettlement::Ended {
            cause: EndedSessionCause::Revoked {},
            time: SessionTime::try_from("2026-12-03T11:20:00.000Z".to_owned())?,
        },
    };
    assert!(
        !store
            .settle_provider_registration(
                &original.target,
                &attachment,
                &ProviderSessionEnding::Unbound,
                21
            )
            .await?
    );
    assert!(
        store
            .settle_provider_registration(&original.target, &attachment, &ending, 25)
            .await?
    );
    store.close().await?;
    let mut store = ProviderOperationStore::open(&path).await?;
    assert!(
        !store
            .settle_provider_registration(&original.target, &attachment, &ending, 30)
            .await?
    );
    assert!(matches!(
        store
            .save_provider_registration(&original.target, &attachment, &binding, 30)
            .await,
        Err(ProviderOperationStoreError::TransitionConflict)
    ));
    assert_eq!(
        store.provider_registration_state(&original.target).await?,
        Some(ProviderRegistrationState::Ended { attachment, ending })
    );
    assert_eq!(store.session_record(&original.target).await?, None);
    Ok(())
}

#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "A collision that changes either row is a test failure."
)]
async fn concurrent_launches_with_the_same_agent_id_leave_one_incumbent() -> TestResult {
    let root = tempfile::tempdir()?;
    let path = root.path().join("provider-operations.sqlite");
    let mut claude_store = ProviderOperationStore::open(&path).await?;
    let mut cursor_store = ProviderOperationStore::open(&path).await?;
    let claude_record = record("claude-local", "shared-id")?;
    let cursor_record = record("cursor-local", "shared-id")?;
    let attachment = attachment()?;
    let claude_launch = launch(HarnessKind::Claude);
    let cursor_launch = launch(HarnessKind::Cursor);

    let (claude_save, cursor_save) = tokio::join!(
        claude_store.record_provider_launch(&claude_record, &attachment, &claude_launch),
        cursor_store.record_provider_launch(&cursor_record, &attachment, &cursor_launch),
    );
    assert!(matches!(
        (&claude_save, &cursor_save),
        (Ok(()), Err(ProviderOperationStoreError::SessionIdCollision))
            | (Err(ProviderOperationStoreError::SessionIdCollision), Ok(()))
    ));
    let (incumbent, incumbent_launch, collision) = if claude_save.is_ok() {
        (claude_record, claude_launch, cursor_record)
    } else {
        (cursor_record, cursor_launch, claude_record)
    };
    claude_store.close().await?;
    cursor_store.close().await?;
    let mut store = ProviderOperationStore::open(&path).await?;
    assert!(matches!(
        store.record_session(&collision).await,
        Err(ProviderOperationStoreError::SessionIdCollision)
    ));
    assert_eq!(
        store.provider_registration_state(&collision.target).await?,
        None
    );
    assert_eq!(
        store.provider_registration_state(&incumbent.target).await?,
        Some(ProviderRegistrationState::Launched {
            attachment,
            launch: incumbent_launch
        })
    );
    Ok(())
}

#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Accepting invalid persisted columns is a test failure."
)]
async fn a_registered_phase_with_no_binding_is_an_invalid_record() -> TestResult {
    let root = tempfile::tempdir()?;
    let path = root.path().join("provider-operations.sqlite");
    let mut store = ProviderOperationStore::open(&path).await?;
    let record = record("claude-local", "incomplete-binding")?;
    store
        .record_provider_launch(&record, &attachment()?, &launch(HarnessKind::Claude))
        .await?;
    store.close().await?;

    let mut writer =
        SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&path)).await?;
    let corrupted = sqlx::query("UPDATE provider_session_records SET registration_phase='registered', registration_launch_json=NULL")
        .execute(&mut writer).await?;
    assert_eq!(corrupted.rows_affected(), 1);
    writer.close().await?;

    let mut store = ProviderOperationStore::open(&path).await?;
    assert!(matches!(
        store.provider_registration_state(&record.target).await,
        Err(ProviderOperationStoreError::InvalidRecord)
    ));
    assert!(matches!(
        store.session_record(&record.target).await,
        Err(ProviderOperationStoreError::InvalidRecord)
    ));
    assert!(matches!(
        store.list_sessions(&record.target.endpoint).await,
        Err(ProviderOperationStoreError::InvalidRecord)
    ));
    Ok(())
}
use codex_router_secret_store::{
    data_key_custody::PooledCredentialDataKey,
    session_secret_sealer::{SessionSecret, SessionSecretContext, SessionSecretSealer},
    test_support::MemoryDataKeyCustody,
};
