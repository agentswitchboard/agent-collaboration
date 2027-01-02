//! Open filled registration and conversation-reset layouts through the real store.
use collaboration_protocol::{
    EndpointRef, ProviderIdentity, ProviderRequestedPolicy, RouterAccess, SessionRef,
};
use sqlx::{
    Connection, SqliteConnection,
    migrate::Migrator,
    sqlite::{SqliteConnectOptions, SqliteJournalMode},
};
use std::{borrow::Cow, path::Path};
use switchboard_session_store::{ProviderOperationStore, ProviderOperationStoreError};
use switchboard_session_store_contracts::{
    ProviderRegistrationAttachment, ProviderRegistrationCreator, ProviderRegistrationLaunch,
    ProviderRegistrationState as State, ProviderSessionBinding, ProviderSessionEnding,
    ProviderSessionRecord, ProviderSessionResumeInputs, SessionDesiredState, StoredEndCause,
    StoredHarness, StoredSessionKind, StoredSessionSettlement, StoredSessionTime,
};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;
const SERVICE: &str = "019abcde-f001-7a23-8b45-6789abcdef20";
const REGISTERED: &str = "019abcde-f001-7a23-8b45-6789abcdef25";
const FINISHED: &str = "019abcde-f001-7a23-8b45-6789abcdef26";
const REVOKED: &str = "019abcde-f001-7a23-8b45-6789abcdef27";

// v0.1.256 switchboard-session-store/src/provider_session_registration.rs stores the
// attachment and launch with snake_case keys. provider_registration_facts.rs supplies
// the tagged session kind, harness, settlement, cause and canonical millisecond time.
const ATTACHMENT: &str = r#"{"machine_id":"019abcde-f001-7a23-8b45-6789abcdef21","organization_id":"019abcde-f001-7a23-8b45-6789abcdef22","enrollment_id":"019abcde-f001-7a23-8b45-6789abcdef23","workspace_id":"019abcde-f001-7a23-8b45-6789abcdef24"}"#;
const LAUNCH: &str = r#"{"agent_program":"claude","session_kind":{"kind":"ordinary"},"creator":{"kind":"router_operator"}}"#;
const ENDED_FOR_GOOD: &str =
    r#"{"state":"ended","cause":{"kind":"endedForGood"},"time":"2026-12-23T12:00:00.000Z"}"#;
const ENDED_REVOKED: &str =
    r#"{"state":"ended","cause":{"kind":"revoked"},"time":"2026-12-23T12:00:00.000Z"}"#;

async fn write_released_rows(path: &Path) -> TestResult<Vec<i64>> {
    write_rows_at(path, 202612230001).await
}
async fn write_rows_at(path: &Path, version: i64) -> TestResult<Vec<i64>> {
    let mut db = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .pragma("auto_vacuum", "INCREMENTAL")
            .journal_mode(SqliteJournalMode::Wal),
    )
    .await?;
    let released = Migrator {
        migrations: Cow::Owned(
            sqlx::migrate!("./migrations")
                .iter()
                .filter(|m| m.version <= version)
                .cloned()
                .collect(),
        ),
        ..Migrator::DEFAULT
    };
    released.run(&mut db).await?;

    // v0.1.256 provider_session_registration_store.rs writes the phase and clears
    // the launch on registration or settlement. provider_session_record.rs writes
    // the unregistered row. Policy and human JSON follow collaboration-protocol/src/
    // access_contract.rs, provider_conversation_contract.rs and provider_identity.rs.
    for (id, phase, launch, central, settlement) in [
        ("launched", Some("launched"), Some(LAUNCH), None, None),
        (
            "registered",
            Some("registered"),
            None,
            Some(REGISTERED),
            None,
        ),
        (
            "finished",
            Some("ended"),
            None,
            Some(FINISHED),
            Some(ENDED_FOR_GOOD),
        ),
        (
            "revoked",
            Some("ended"),
            None,
            Some(REVOKED),
            Some(ENDED_REVOKED),
        ),
        ("legacy", None, None, None, None),
        // Deliberate damage: the registered phase requires its Central id.
        ("damaged", Some("registered"), None, None, None),
    ] {
        sqlx::query(
            r#"INSERT INTO provider_session_records (
                target_service_id, target_endpoint_id, target_session_id, working_directory,
                requested_policy_json, created_by_json, approver_json, updated_at_ms,
                requested_mode, registration_phase, registration_attachment_json,
                registration_launch_json, central_session_id, central_settlement_json
            ) VALUES (?, 'claude-local', ?, '/fixture/project', '{"access":"write-restricted"}',
                '{"humanId":"creator"}', '{"humanId":"approver"}', 1798027200000,
                'default', ?, ?, ?, ?, ?)"#,
        )
        .bind(SERVICE)
        .bind(id)
        .bind(phase)
        .bind(phase.map(|_| ATTACHMENT))
        .bind(launch)
        .bind(central)
        .bind(settlement)
        .execute(&mut db)
        .await?;
    }
    let versions = sqlx::query_scalar("SELECT version FROM _sqlx_migrations ORDER BY version")
        .fetch_all(&mut db)
        .await?;
    db.close().await?;
    Ok(versions)
}

fn target(id: &str) -> TestResult<SessionRef> {
    Ok(SessionRef {
        endpoint: EndpointRef {
            service_id: SERVICE.to_owned().try_into()?,
            endpoint_id: "claude-local".to_owned().try_into()?,
        },
        session_id: id.to_owned().try_into()?,
    })
}

fn expected_record(id: &str) -> TestResult<ProviderSessionRecord> {
    Ok(ProviderSessionRecord {
        desired_state: if id == "finished" {
            SessionDesiredState::Archived
        } else {
            SessionDesiredState::Open
        },
        target: target(id)?,
        antigravity_account_id: None,
        working_directory: "/fixture/project".to_owned().try_into()?,
        requested_policy: ProviderRequestedPolicy {
            access: RouterAccess::WriteRestricted,
        },
        created_by: ProviderIdentity::try_human("creator".into())?,
        approver: ProviderIdentity::try_human("approver".into())?,
        updated_at_ms: 1798027200000,
        resume: ProviderSessionResumeInputs {
            requested_mode: Some("default".into()),
            ..Default::default()
        },
    })
}

fn expected_states() -> TestResult<[(&'static str, State); 5]> {
    let attachment = ProviderRegistrationAttachment {
        machine_id: "019abcde-f001-7a23-8b45-6789abcdef21".parse()?,
        organization_id: "019abcde-f001-7a23-8b45-6789abcdef22".parse()?,
        enrollment_id: "019abcde-f001-7a23-8b45-6789abcdef23".parse()?,
        workspace_id: "019abcde-f001-7a23-8b45-6789abcdef24".parse()?,
    };
    let ended = |id: &str, cause| -> TestResult<State> {
        Ok(State::Ended {
            attachment: attachment.clone(),
            ending: ProviderSessionEnding::Settled {
                central_session_id: id.parse()?,
                settlement: StoredSessionSettlement::Ended {
                    cause,
                    time: "2026-12-23T12:00:00.000Z".to_owned().try_into()?,
                },
            },
        })
    };
    Ok([
        (
            "launched",
            State::Launched {
                attachment: attachment.clone(),
                launch: ProviderRegistrationLaunch {
                    central_grant_origin: false,
                    agent_program: StoredHarness::Claude,
                    creator: ProviderRegistrationCreator::RouterOperator,
                    session_kind: StoredSessionKind::Ordinary {},
                },
            },
        ),
        (
            "registered",
            State::Registered {
                attachment: attachment.clone(),
                binding: ProviderSessionBinding::new(REGISTERED.parse()?),
            },
        ),
        (
            "finished",
            ended(FINISHED, StoredEndCause::EndedForGood {})?,
        ),
        ("revoked", ended(REVOKED, StoredEndCause::Revoked {})?),
        ("legacy", State::Legacy),
    ])
}

#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Report the exact registration or visibility mismatch."
)]
async fn released_registrations_keep_their_state_without_inventing_an_archive_generation()
-> TestResult {
    let root = tempfile::tempdir()?;
    let path = root.path().join("provider-operations.sqlite");
    let versions = write_released_rows(&path).await?;
    assert_eq!(
        versions,
        [
            202609200001,
            202609240001,
            202609240002,
            202609250001,
            202611170001,
            202612030001,
            202612040001,
            202612110001,
            202612220001,
            202612230001,
        ]
    );
    let mut store = ProviderOperationStore::open(&path).await?;

    let damaged = target("damaged")?;
    assert!(matches!(
        store.provider_registration_state(&damaged).await,
        Err(ProviderOperationStoreError::InvalidRecord)
    ));
    assert!(matches!(
        store.session_target(&"damaged".parse()?).await,
        Err(ProviderOperationStoreError::InvalidRecord)
    ));
    assert!(matches!(
        store.session_record(&damaged).await,
        Err(ProviderOperationStoreError::InvalidRecord)
    ));

    for (id, expected) in expected_states()? {
        let target = target(id)?;
        let desired = if id == "finished" {
            switchboard_session_store_contracts::SessionDesiredState::Archived
        } else {
            switchboard_session_store_contracts::SessionDesiredState::Open
        };
        assert_eq!(
            store.session_desired_state_by_id(&id.parse()?).await?,
            Some(desired)
        );
        assert_eq!(
            store
                .session_state_with_closures_by_id(&id.parse()?)
                .await?,
            Some((desired, 0))
        );
        let readable =
            matches!(expected, State::Legacy | State::Registered { .. }) || id == "finished";
        assert_eq!(
            store.provider_registration_state(&target).await?,
            Some(expected),
            "{id}"
        );
        let record = expected_record(id)?;
        assert_eq!(
            store.session_record(&target).await?,
            readable.then_some(record),
            "{id}"
        );
        assert!(
            store.archived_session(&id.parse()?).await?.is_none(),
            "{id}"
        );
        assert!(!store.awaiting_settlement(&target).await?, "{id}");
    }
    let parent = target("registered")?;
    let id = "registered".parse()?;
    let Some(State::Registered {
        attachment,
        binding,
    }) = store.provider_registration_state(&parent).await?
    else {
        return Err("missing registered parent".into());
    };
    for (state, count) in [
        (SessionDesiredState::Closed { closed_at_ms: 1 }, 1),
        (SessionDesiredState::Closed { closed_at_ms: 2 }, 1),
        (SessionDesiredState::Open, 1),
        (SessionDesiredState::Closed { closed_at_ms: 3 }, 2),
        (SessionDesiredState::Open, 2),
    ] {
        assert!(
            store
                .set_session_desired_state(&parent, state, 1798027200001)
                .await?
        );
        assert_eq!(
            store.session_state_with_closures_by_id(&id).await?,
            Some((state, count))
        );
    }
    let generation = workspace_ids::AttachmentGeneration::try_from(7_u64)?;
    store
        .save_attachment_generation(
            &parent,
            &attachment,
            &binding.central_session_id,
            generation,
            1798027200002,
        )
        .await?;
    let ending = ProviderSessionEnding::Settled {
        central_session_id: binding.central_session_id,
        settlement: StoredSessionSettlement::Ended {
            cause: StoredEndCause::EndedForGood {},
            time: StoredSessionTime::try_from("2026-12-24T11:20:00.000Z".to_owned())?,
        },
    };
    assert!(
        store
            .settle_provider_registration(&parent, &attachment, &ending, 1798027200003)
            .await?
    );
    store.close().await?;
    let mut reopened = ProviderOperationStore::open(&path).await?;
    assert_eq!(
        reopened.session_state_with_closures_by_id(&id).await?,
        Some((SessionDesiredState::Archived, 2))
    );
    assert_eq!(
        reopened
            .session_record(&parent)
            .await?
            .ok_or("missing archive")?
            .desired_state,
        SessionDesiredState::Archived
    );
    let history = reopened
        .archived_session(&id)
        .await?
        .ok_or("missing history")?;
    assert_eq!((history.target, history.generation), (parent, generation));
    reopened.close().await?;
    Ok(())
}

#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Report the exact row or transcript mismatch while propagating store errors."
)]
async fn model_and_effort_upgrade_preserves_resets_and_registration_visibility() -> TestResult {
    let root = tempfile::tempdir()?;
    let path = root.path().join("operations.sqlite");
    let versions = write_rows_at(&path, 20261229000001).await?;
    assert_eq!(versions.last(), Some(&20261229000001));
    let mut db =
        SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&path)).await?;
    let reset = sqlx::query(
        "UPDATE provider_session_records
         SET provider_resume_session_id = 'inner-' || target_session_id
         WHERE target_session_id IN ('registered', 'legacy')",
    )
    .execute(&mut db)
    .await?;
    assert_eq!(reset.rows_affected(), 2);
    sqlx::query("UPDATE provider_session_records SET desired_state='archived' WHERE target_session_id='finished'")
        .execute(&mut db).await?;
    db.close().await?;

    let mut store = ProviderOperationStore::open(&path).await?;
    let mut expected_list = Vec::new();
    for (id, state) in expected_states()? {
        let outer = target(id)?;
        assert_eq!(
            store.provider_registration_state(&outer).await?,
            Some(state),
            "{id}"
        );
        let actual = store.session_record(&outer).await?;
        if matches!(id, "launched" | "revoked") {
            assert_eq!(actual, None, "{id}");
            continue;
        }
        let inner = match id {
            "registered" | "legacy" => Some(format!("inner-{id}").try_into()?),
            _ => None,
        };
        let mut expected = expected_record(id)?;
        expected.resume.provider_resume_session_id = inner;
        assert_eq!(actual.as_ref(), Some(&expected), "{id}");
        expected_list.push(expected);
    }
    assert!(matches!(
        store.session_record(&target("damaged")?).await,
        Err(ProviderOperationStoreError::InvalidRecord)
    ));
    expected_list.sort_by(|a, b| a.target.session_id.cmp(&b.target.session_id));
    let outer = target("registered")?;
    assert_eq!(store.list_sessions(&outer.endpoint).await?, expected_list);
    store
        .record_session_selection(&outer, Some("sonnet"), Some("high"), 1798027200001)
        .await?;
    store.close().await?;

    let mut db =
        SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&path)).await?;
    let installed: Vec<i64> =
        sqlx::query_scalar("SELECT version FROM _sqlx_migrations WHERE success ORDER BY version")
            .fetch_all(&mut db)
            .await?;
    db.close().await?;
    assert_eq!(
        installed,
        [
            versions,
            vec![
                20261230000001,
                20261230000002,
                20270101000001,
                20270102000001
            ]
        ]
        .concat()
    );
    let mut reopened = ProviderOperationStore::open(&path).await?;
    let saved = reopened
        .session_record(&outer)
        .await?
        .ok_or("missing registered session")?;
    assert_eq!(saved.target, outer);
    assert_eq!(
        saved
            .resume
            .provider_resume_session_id
            .map(String::from)
            .as_deref(),
        Some("inner-registered")
    );
    assert_eq!(saved.resume.requested_model.as_deref(), Some("sonnet"));
    assert_eq!(saved.resume.requested_effort.as_deref(), Some("high"));
    reopened.close().await?;
    Ok(())
}

#[tokio::test]
async fn filled_store_preserves_outer_session_and_round_trips_latest_inner_conversation() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("operations.sqlite");
    let versions = write_rows_at(&path, 20261228000002).await.unwrap();
    assert_eq!(versions.last(), Some(&20261228000002));
    let outer = target("legacy").unwrap();
    let mut store = ProviderOperationStore::open(&path).await.unwrap();
    let record = store.session_record(&outer).await.unwrap().unwrap();
    assert_eq!(record.resume.requested_mode.as_deref(), Some("default"));
    assert!(record.resume.provider_resume_session_id.is_none());
    for id in ["one", "two"] {
        store
            .record_provider_resume_session_id(&outer, &id.to_owned().try_into().unwrap(), 1)
            .await
            .unwrap();
    }
    store.record_session(&record).await.unwrap();
    drop(store);
    let mut store = ProviderOperationStore::open(&path).await.unwrap();
    let saved = store.session_record(&outer).await.unwrap().unwrap();
    assert_eq!(saved.target, outer);
    assert_eq!(
        saved
            .resume
            .provider_resume_session_id
            .map(String::from)
            .as_deref(),
        Some("two")
    );
    let mut db = SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&path))
        .await
        .unwrap();
    for bad in ["", "a\0b"] {
        sqlx::query("UPDATE provider_session_records SET provider_resume_session_id=? WHERE target_session_id='legacy'").bind(bad).execute(&mut db).await.unwrap();
        assert!(matches!(
            store.session_record(&outer).await,
            Err(ProviderOperationStoreError::InvalidRecord)
        ));
        let rows = store.list_sessions(&outer.endpoint).await.unwrap();
        assert!(!rows.iter().any(|r| r.target == outer));
        let good = target("registered").unwrap();
        assert!(rows.iter().any(|r| r.target == good));
    }
}

#[tokio::test]
async fn an_upgrade_never_authorizes_recreating_existing_histories() {
    for version in [20261230000001, 20261230000002, 20270101000001] {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("before-empty-flag.sqlite");
        let versions = write_rows_at(&path, version).await.unwrap();
        assert_eq!(versions.last(), Some(&version));
        let mut store = ProviderOperationStore::open(&path).await.unwrap();
        for id in ["registered", "legacy"] {
            let record = store
                .session_record(&target(id).unwrap())
                .await
                .unwrap()
                .expect("existing session missing");
            assert_eq!(record, expected_record(id).unwrap());
            assert!(!record.resume.empty_unprompted);
        }
        store.close().await.unwrap();
    }
}

#[tokio::test]
async fn invalid_empty_proof_refuses_the_saved_session() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("invalid-flag.sqlite");
    write_rows_at(&path, 20270102000001).await.unwrap();
    let mut db = SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&path))
        .await
        .unwrap();
    sqlx::query("PRAGMA ignore_check_constraints=ON")
        .execute(&mut db)
        .await
        .unwrap();
    let damaged = sqlx::query(
        "UPDATE provider_session_records SET empty_unprompted=2 WHERE target_session_id='legacy'",
    )
    .execute(&mut db)
    .await
    .unwrap();
    assert_eq!(damaged.rows_affected(), 1);
    db.close().await.unwrap();
    let mut store = ProviderOperationStore::open(&path).await.unwrap();
    assert!(matches!(
        store.session_record(&target("legacy").unwrap()).await,
        Err(ProviderOperationStoreError::InvalidRecord)
    ));
    assert!(
        store
            .session_record(&target("registered").unwrap())
            .await
            .unwrap()
            .is_some()
    );
    store.close().await.unwrap();
}
