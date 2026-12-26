//! Upgrade the last shipped provider and credential schemas together.
use super::*;
use std::{
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::Path,
};
use switchboard_credentials_store::{
    CredentialsStore, SessionCredentialStoreError, StoredCredentialState,
};
use switchboard_session_store_contracts::SessionDesiredState::{Archived, Closed, Open};

async fn previous_database(
    path: &Path,
    migrations: sqlx::migrate::Migrator,
    version: i64,
) -> TestResult<SqliteConnection> {
    fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(path)?;
    let mut db =
        SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(path)).await?;
    sqlx::migrate::Migrator::with_migrations(
        migrations
            .iter()
            .filter(|m| m.version <= version)
            .cloned()
            .collect(),
    )
    .run(&mut db)
    .await?;
    Ok(db)
}

/// The account that every session of the filled store ran on, but the legacy one.
const ACCOUNT: &str = "019abcde-f001-7a23-8b45-6789abcdef31";

async fn seed_previous_sessions(path: &Path, credentials_path: &Path) -> TestResult {
    let mut db = previous_database(path, sqlx::migrate!("./migrations"), 202612230001).await?;
    let mut credentials = previous_database(
        credentials_path,
        sqlx::migrate!("../switchboard-credentials-store/migrations"),
        20261204000001,
    )
    .await?;
    let attachment = attachment()?;
    let attachment_json = serde_json::to_string(&attachment)?;
    let launch_json = serde_json::to_string(&launch(StoredHarness::Claude))?;
    let revoked =
        r#"{"state":"ended","cause":{"kind":"revoked"},"time":"2026-12-20T00:00:00.000Z"}"#;
    let archived =
        r#"{"state":"ended","cause":{"kind":"endedForGood"},"time":"2026-12-20T00:00:00.000Z"}"#;
    for (name, phase, central, settlement) in [
        ("legacy", None, None, None),
        ("launched", Some("launched"), None, None),
        ("registered", Some("registered"), Some(CENTRAL_ID), None),
        ("unbound", Some("ended"), None, None),
        (
            "detached",
            Some("ended"),
            Some("019abcde-f001-7a23-8b45-6789abcdef26"),
            None,
        ),
        (
            "revoked",
            Some("ended"),
            Some("019abcde-f001-7a23-8b45-6789abcdef27"),
            Some(revoked),
        ),
        (
            "archived",
            Some("ended"),
            Some("019abcde-f001-7a23-8b45-6789abcdef28"),
            Some(archived),
        ),
    ] {
        let source = record("claude-local", name)?;
        sqlx::query("INSERT INTO provider_session_records(
          target_service_id,target_endpoint_id,target_session_id,working_directory,requested_policy_json,
          created_by_json,approver_json,updated_at_ms,registration_phase,registration_attachment_json,
          registration_launch_json,central_session_id,central_settlement_json,account_profile_id)
          VALUES (?,'claude-local',?,'/fixture/project',?,?,?,10,?,?,?,?,?,?)")
          .bind(SERVICE_ID).bind(name).bind(serde_json::to_string(&source.requested_policy)?)
          .bind(serde_json::to_string(&source.created_by)?).bind(serde_json::to_string(&source.approver)?)
          .bind(phase).bind(phase.map(|_|attachment_json.as_str())).bind((name=="launched").then_some(launch_json.as_str()))
          .bind(central).bind(settlement).bind((name!="legacy").then_some(ACCOUNT)).execute(&mut db).await?;
    }
    for (central, agent) in [
        (CENTRAL_ID, "registered"),
        ("019abcde-f001-7a23-8b45-6789abcdef29", "interactive"),
    ] {
        sqlx::query("INSERT INTO session_credentials(central_session_id,machine_id,organization_id,enrollment_id,
           workspace_id,agent_program,endpoint_service_id,endpoint_id,agent_session_id,secret_sealed,attachment_generation,
           secret_generation,created_at,updated_at) VALUES (?,?,?,?,?,'claude',?,'claude-local',?,X'010203',2,3,1,9)")
           .bind(central).bind(attachment.machine_id.as_str()).bind(attachment.organization_id.as_str())
           .bind(attachment.enrollment_id.as_str()).bind(attachment.workspace_id.as_str()).bind(SERVICE_ID).bind(agent)
           .execute(&mut credentials).await?;
    }
    credentials.close().await?;
    db.close().await?;
    Ok(())
}

#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Assertions pin the release upgrade and restart outcomes."
)]
async fn only_ended_for_good_is_archived_and_both_stores_keep_closure_across_restart() -> TestResult
{
    let root = tempfile::tempdir()?;
    fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700))?;
    let path = root.path().join("provider-operations.sqlite");
    let credentials_path = root.path().join("credentials.sqlite");
    seed_previous_sessions(&path, &credentials_path).await?;
    let mut store = ProviderOperationStore::open(&path).await?;
    let mut credentials = CredentialsStore::open(&credentials_path).await?;
    let mut registered = record("claude-local", "registered")?;
    registered.account_profile_id = Some(ACCOUNT.to_owned().try_into()?);
    let archived = record("claude-local", "archived")?;
    let legacy = record("claude-local", "legacy")?;
    for name in [
        "legacy",
        "launched",
        "registered",
        "unbound",
        "detached",
        "revoked",
        "archived",
    ] {
        let id = name.parse()?;
        let target = record("claude-local", name)?.target;
        let desired = if name == "archived" { Archived } else { Open };
        let readable = matches!(name, "legacy" | "registered" | "archived");
        assert!(
            store.provider_registration_state(&target).await?.is_some(),
            "{name}"
        );
        assert_eq!(
            store.session_desired_state_by_id(&id).await?,
            Some(desired),
            "{name}"
        );
        assert_eq!(
            store.session_target(&id).await?,
            readable.then_some(target.clone()),
            "{name}"
        );
        assert_eq!(
            store
                .session_record(&target)
                .await?
                .map(|r| r.desired_state),
            readable.then_some(desired),
            "{name}"
        );
    }
    let listed = store.list_sessions(&registered.target.endpoint).await?;
    assert_eq!(listed.len(), 3);
    assert_eq!(listed[0].target, archived.target);
    assert_eq!(listed[0].desired_state, Archived);
    assert_eq!(listed[0].account_profile_id, registered.account_profile_id);
    assert_eq!(listed[1], legacy);
    assert_eq!(listed[2], registered);
    assert_eq!(store.unsettled_provider_registrations().await?.len(), 2);
    for desired in [Open, Closed { closed_at_ms: 1 }] {
        assert!(matches!(
            store
                .set_session_desired_state(&archived.target, desired, 11)
                .await,
            Err(ProviderOperationStoreError::TransitionConflict)
        ));
    }

    let enrollment = attachment()?;
    let enrollment_id = enrollment.enrollment_id.as_str();
    let closed = Closed { closed_at_ms: 11 };
    for target in [&registered.target, &legacy.target] {
        assert!(store.set_session_desired_state(target, closed, 12).await?);
        assert!(store.set_session_desired_state(target, closed, 13).await?);
    }
    store.record_session(&legacy).await?;
    let rows = store.closed_provider_sessions(enrollment_id).await?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].target, registered.target);
    let credential = credentials
        .lookup_session_credential_by_central_id(&rows[0].binding.central_session_id)
        .await?
        .ok_or("missing linked credential")?;
    assert_eq!(credential.agent_session_id.as_str(), "registered");
    assert_eq!(credential.desired_state, StoredCredentialState::Open);
    assert_eq!(credential.sealed_secret(), &[1, 2, 3]);
    let interactive_id = "interactive".parse()?;
    let interactive = credentials
        .lookup_session_credential_by_agent_session_id(&interactive_id)
        .await?
        .ok_or("missing interactive session")?;
    let central = &interactive.central_session_id;
    let closed_credential = StoredCredentialState::Closed { closed_at_ms: 11 };
    assert!(matches!(
        credentials
            .set_session_desired_state(central, 1, closed_credential, 12)
            .await,
        Err(SessionCredentialStoreError::StaleAttachmentGeneration { .. })
    ));
    assert!(
        credentials
            .set_session_desired_state(central, 2, closed_credential, 12)
            .await?
    );
    store.close().await?;
    credentials.close().await?;

    let mut store = ProviderOperationStore::open(&path).await?;
    let mut credentials = CredentialsStore::open(&credentials_path).await?;
    for (target, account) in [
        (&registered.target, registered.account_profile_id),
        (&legacy.target, None),
    ] {
        let row = store
            .session_record(target)
            .await?
            .ok_or("missing closed row")?;
        assert_eq!(row.desired_state, closed);
        assert_eq!(row.account_profile_id, account);
        assert!(store.set_session_desired_state(target, Open, 14).await?);
        assert!(store.set_session_desired_state(target, Open, 15).await?);
    }
    assert_eq!(
        credentials
            .session_desired_state_by_id(&interactive_id)
            .await?,
        Some(closed_credential)
    );
    let rows = credentials
        .closed_session_credentials(enrollment_id)
        .await?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].central_session_id, *central);
    assert_eq!(rows[0].desired_state, closed_credential);
    assert_eq!(rows[0].secret_generation, 3);
    assert_eq!(rows[0].sealed_secret(), interactive.sealed_secret());
    assert!(
        credentials
            .set_session_desired_state(central, 2, StoredCredentialState::Open, 14)
            .await?
    );
    assert!(
        credentials
            .closed_session_credentials(enrollment_id)
            .await?
            .is_empty()
    );
    assert!(
        store
            .closed_provider_sessions(enrollment_id)
            .await?
            .is_empty()
    );
    assert!(
        store
            .set_session_desired_state(&registered.target, Closed { closed_at_ms: 16 }, 16)
            .await?
    );
    let ending = ProviderSessionEnding::Settled {
        central_session_id: CENTRAL_ID.parse()?,
        settlement: StoredSessionSettlement::Ended {
            cause: StoredEndCause::EndedForGood {},
            time: "2026-12-25T01:02:03.000Z".to_owned().try_into()?,
        },
    };
    assert!(
        store
            .settle_provider_registration(&registered.target, &enrollment, &ending, 17)
            .await?
    );
    assert_eq!(
        store
            .session_record(&registered.target)
            .await?
            .ok_or("missing archived row")?
            .desired_state,
        Archived
    );
    assert!(matches!(
        store
            .set_session_desired_state(&registered.target, Open, 18)
            .await,
        Err(ProviderOperationStoreError::TransitionConflict)
    ));
    credentials.close().await?;
    store.close().await?;
    Ok(())
}

#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Assertions check strict stored state and inventory isolation."
)]
async fn malformed_desired_states_fail_closed_without_hiding_a_healthy_session() -> TestResult {
    let root = tempfile::tempdir()?;
    fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700))?;
    let path = root.path().join("provider-operations.sqlite");
    let credentials_path = root.path().join("credentials.sqlite");
    seed_previous_sessions(&path, &credentials_path).await?;
    let mut store = ProviderOperationStore::open(&path).await?;
    let mut credentials = CredentialsStore::open(&credentials_path).await?;
    let target = record("claude-local", "registered")?.target;
    let id = "registered".parse()?;
    let mut db =
        SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(path)).await?;
    let mut raw_credentials =
        SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(credentials_path))
            .await?;
    let interactive = "interactive".parse()?;
    for (tag, stamp) in [
        ("open", Some(0_i64)),
        ("closed", None),
        ("closed", Some(-1)),
        ("archived", Some(3)),
        ("unknown", None),
    ] {
        sqlx::query("UPDATE provider_session_records SET desired_state=?,closed_at_ms=? WHERE target_session_id='registered'")
          .bind(tag).bind(stamp).execute(&mut db).await?;
        sqlx::query("UPDATE session_credentials SET desired_state=?,closed_at_ms=? WHERE agent_session_id='interactive'")
          .bind(tag).bind(stamp).execute(&mut raw_credentials).await?;
        assert!(matches!(
            store.session_record(&target).await,
            Err(ProviderOperationStoreError::InvalidRecord)
        ));
        assert!(matches!(
            store.session_desired_state_by_id(&id).await,
            Err(ProviderOperationStoreError::InvalidRecord)
        ));
        assert!(matches!(
            store.set_session_desired_state(&target, Open, 30).await,
            Err(ProviderOperationStoreError::InvalidRecord)
        ));
        let listed = store.list_sessions(&target.endpoint).await?;
        assert_eq!(listed.len(), 2);
        assert!(listed.iter().all(|row| row.target != target));
        assert!(matches!(
            credentials.session_desired_state_by_id(&interactive).await,
            Err(SessionCredentialStoreError::InvalidRecord)
        ));
        assert!(matches!(
            credentials
                .lookup_session_credential_by_agent_session_id(&interactive)
                .await,
            Err(SessionCredentialStoreError::InvalidRecord)
        ));
    }
    raw_credentials.close().await?;
    db.close().await?;
    credentials.close().await?;
    store.close().await?;
    Ok(())
}
