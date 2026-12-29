use crate::{ProviderOperationStore, ProviderOperationStoreError, SharedSessionStore};
use collaboration_protocol::{
    ConversationBindingIdentity, ProviderIdentity, ProviderOperationEffect, ProviderOperationKind,
    ProviderOperationStage, ProviderReconciliationState, ProviderRequestedPolicy, RouterAccess,
    SessionRef,
};
use serde_json::json;
use std::{
    sync::Arc,
    task::{Context, Waker},
};
use switchboard_session_store_contracts::{
    ProviderOperationAdmission, ProviderOperationAdmissionResult, ProviderRegistrationAttachment,
    ProviderRegistrationCreator, ProviderRegistrationLaunch, ProviderRegistrationState,
    ProviderSessionBinding, ProviderSessionRecord, ProviderSessionResumeInputs, SessionStore,
    SessionStoreError, SessionStoreReadPort, StoredHarness, StoredSessionKind,
};
use tokio::sync::Mutex;

type TestResult<Value = ()> = Result<Value, Box<dyn std::error::Error>>;
const SERVICE_ID: &str = "019abcde-f001-7a23-8b45-6789abcdef20";

fn managed_session_record() -> TestResult<ProviderSessionRecord> {
    let target: SessionRef = serde_json::from_value(json!({
        "endpoint": { "endpointId": "claude-local", "serviceId": SERVICE_ID },
        "sessionId": "managed",
    }))?;
    let authority: ProviderIdentity = serde_json::from_value(json!({"humanId": "fixture-owner"}))?;
    Ok(ProviderSessionRecord {
        account_profile_id: None,
        desired_state: Default::default(),
        antigravity_account_id: None,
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

fn registration_attachment() -> TestResult<ProviderRegistrationAttachment> {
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

fn registration_launch(agent_program: StoredHarness) -> ProviderRegistrationLaunch {
    ProviderRegistrationLaunch {
        central_grant_origin: false,
        agent_program,
        session_kind: StoredSessionKind::Ordinary {},
        creator: ProviderRegistrationCreator::RouterOperator,
    }
}

#[test]
fn storage_errors_keep_each_runtime_outcome() {
    use ProviderOperationStoreError as Sqlite;
    use SessionStoreError as Contract;
    use sqlite_storage_maintenance::SqliteStorageMaintenanceError;
    use switchboard_credentials_store::CredentialsStoreError;

    for (source, expected) in [
        (
            Sqlite::Database(sqlx::Error::RowNotFound),
            Contract::CommitOutcomeUnknown,
        ),
        (Sqlite::InvalidIdentity, Contract::InvalidIdentity),
        (Sqlite::InvalidRecord, Contract::InvalidRecord),
        (Sqlite::NotFound, Contract::NotFound),
        (Sqlite::TransitionConflict, Contract::TransitionConflict),
        (Sqlite::SessionIdCollision, Contract::SessionIdCollision),
        (
            Sqlite::Migration(sqlx::migrate::MigrateError::VersionMissing(1)),
            Contract::CommitOutcomeUnknown,
        ),
        (
            Sqlite::StorageMaintenance(
                SqliteStorageMaintenanceError::IncrementalAutoVacuumNotEnabled,
            ),
            Contract::CommitOutcomeUnknown,
        ),
        (
            Sqlite::LegacyCredentialMigration(CredentialsStoreError::InvalidDatabasePath),
            Contract::CommitOutcomeUnknown,
        ),
    ] {
        assert_eq!(Contract::from(source), expected);
        assert_eq!(Contract::from(Sqlite::from(expected)), expected);
    }
}

#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Assertions check outcomes while fixture errors propagate."
)]
async fn one_guard_excludes_readers_and_writers_even_after_a_lost_dispatch_receipt() -> TestResult {
    let root = tempfile::tempdir()?;
    let mut store = ProviderOperationStore::open(&root.path().join("operations.sqlite")).await?;
    let session = managed_session_record()?;
    let admission = ProviderOperationAdmission {
        operation_id: "019abcde-f001-7a23-8b45-6789abcdef26"
            .to_owned()
            .try_into()?,
        operation_kind: ProviderOperationKind::ConversationPrompt,
        binding: ConversationBindingIdentity::ExternalProvider {
            binding: serde_json::from_value(json!({
                "endpoint":session.target.endpoint,
                "bindingId":"fixture-binding",
                "runtime":{"provider":"claudeCode","runtimeName":"fixture","runtimeVersion":"1"},
                "transport":"stdioAcp",
                "generation":{"serviceEpoch":"019abcde-f001-7a23-8b45-6789abcdef21","generation":1},
                "capabilities":[{"name":"prompt","status":"supported","evidence":"advertised"}]
            }))?,
        },
        admitted_at_ms: 1,
    };
    let id = admission.operation_id.clone();
    store.fail_next_dispatch_mark_receipt_of(&id);
    let concrete = Arc::new(Mutex::new(store));
    let shared = SharedSessionStore::new(Arc::clone(&concrete));
    let writer: &dyn SessionStore = &shared;
    let reader: &dyn SessionStoreReadPort = &shared;
    let mut guard = writer.lock().await;
    assert_eq!(
        guard.mark_may_have_dispatched(&id, 2).await,
        Err(SessionStoreError::NotFound)
    );
    assert_eq!(
        guard
            .admit_with_target(
                admission.clone(),
                Some(&session.target),
                None,
                None,
                Box::new(|| false)
            )
            .await?,
        None
    );
    assert_eq!(guard.inspect(&id).await?, None);
    let admitted = guard
        .admit_with_target(
            admission,
            Some(&session.target),
            None,
            None,
            Box::new(|| true),
        )
        .await?;
    assert!(matches!(
        admitted,
        Some(ProviderOperationAdmissionResult::Admitted(_))
    ));
    assert_eq!(
        guard
            .mark_may_have_dispatched_if(&id, 2, Box::new(|| false))
            .await?,
        None
    );
    assert_eq!(
        guard.inspect(&id).await?.ok_or("lost admission")?.stage,
        ProviderOperationStage::Admitted
    );
    let mut authorized = true;
    assert_eq!(
        guard
            .mark_may_have_dispatched_if(&id, 3, Box::new(|| std::mem::take(&mut authorized)))
            .await,
        Err(SessionStoreError::CommitOutcomeUnknown)
    );
    assert!(!authorized);
    let dispatched = guard.inspect(&id).await?.ok_or("lost dispatch")?;
    assert_eq!(dispatched.stage, ProviderOperationStage::MayHaveDispatched);
    assert_eq!(dispatched.dispatched_at_ms, Some(3));
    assert_eq!(dispatched.target.as_ref(), Some(&session.target));

    let mut read = reader.session_record(&session.target);
    let mut write = writer.lock();
    assert!(concrete.try_lock().is_err());
    assert!(
        read.as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_pending()
    );
    assert!(
        write
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_pending()
    );
    guard
        .record_terminal(
            &id,
            ProviderOperationEffect::Applied,
            ProviderReconciliationState::Confirmed,
            None,
            4,
        )
        .await?;
    guard.record_session(&session).await?;
    assert_eq!(
        guard.reopen_registration_state(&session.target).await?,
        Some(ProviderRegistrationState::Legacy)
    );
    drop(guard);
    let (saved, mut next) = tokio::join!(read, write);
    assert_eq!(saved?, Some(session));
    let terminal = next.inspect(&id).await?.ok_or("lost terminal")?;
    assert_eq!(terminal.stage, ProviderOperationStage::Terminal);
    assert_eq!(terminal.effect, ProviderOperationEffect::Applied);
    assert_eq!(terminal.terminal_at_ms, Some(4));
    assert_eq!(
        next.mark_may_have_dispatched(&id, 5).await,
        Err(SessionStoreError::TransitionConflict)
    );
    Ok(())
}

#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Assertions check outcomes while fixture errors propagate."
)]
async fn registration_scope_survives_reopen_and_read_visibility_is_enforced() -> TestResult {
    let root = tempfile::tempdir()?;
    let store = ProviderOperationStore::open(&root.path().join("operations.sqlite")).await?;
    let concrete = Arc::new(Mutex::new(store));
    let shared = SharedSessionStore::new(Arc::clone(&concrete));
    let writer: &dyn SessionStore = &shared;
    let reader: &dyn SessionStoreReadPort = &shared;
    let session = managed_session_record()?;
    let target = &session.target;
    let id = "managed".parse()?;
    let attachment = registration_attachment()?;
    let binding = ProviderSessionBinding::new("019abcde-f001-7a23-8b45-6789abcdef25".parse()?);
    let expected = Some((
        target.clone(),
        attachment.clone(),
        binding.central_session_id.clone(),
    ));
    let mut guard = writer.lock().await;
    assert_eq!(
        guard
            .record_provider_launch(
                &session,
                &attachment,
                &registration_launch(StoredHarness::Cursor)
            )
            .await,
        Err(SessionStoreError::InvalidRecord)
    );
    guard
        .record_provider_launch(
            &session,
            &attachment,
            &registration_launch(StoredHarness::Claude),
        )
        .await?;
    assert_eq!(
        guard
            .record_provider_launch(
                &session,
                &attachment,
                &registration_launch(StoredHarness::Claude)
            )
            .await,
        Err(SessionStoreError::SessionIdCollision)
    );
    assert_eq!(guard.lookup_registered_scope(&id).await?, None);
    guard
        .save_provider_registration(target, &attachment, &binding, 10)
        .await?;
    let registered = Some(ProviderRegistrationState::Registered {
        attachment,
        binding,
    });
    assert_eq!(guard.reopen_registration_state(target).await?, registered);
    assert_eq!(guard.lookup_registered_scope(&id).await?, expected);
    drop(guard);
    assert_eq!(reader.lookup_registered_scope(&id).await?, expected);
    assert_eq!(
        reader.provider_registration_state(target).await?,
        registered
    );
    assert_eq!(
        reader.list_sessions(&target.endpoint).await?,
        std::slice::from_ref(&session)
    );
    assert!(!reader.managed_session_read_denied(target).await?);
    concrete
        .lock()
        .await
        .restrict_registered_reads(|_, _| false);
    assert!(reader.managed_session_read_denied(target).await?);
    assert_eq!(reader.session_record(target).await?, None);
    assert_eq!(
        writer.lock().await.session_state_for_target(target).await?,
        None
    );
    assert!(reader.list_sessions(&target.endpoint).await?.is_empty());
    assert_eq!(reader.lookup_registered_scope(&id).await?, expected);
    Ok(())
}

#[tokio::test]
async fn grok_local_survives_scoped_reads_without_an_acp_registration() {
    let root = tempfile::tempdir().unwrap();
    let mut store = ProviderOperationStore::open(&root.path().join("operations.sqlite"))
        .await
        .unwrap();
    let _scope = store.restrict_registered_reads(|_, _| false);
    let shared = SharedSessionStore::new(Arc::new(Mutex::new(store)));
    let mut record = managed_session_record().unwrap();
    record.target.endpoint.endpoint_id = "grok-local".to_owned().try_into().unwrap();

    shared.lock().await.record_session(&record).await.unwrap();

    assert_eq!(
        shared.session_record(&record.target).await.unwrap(),
        Some(record.clone())
    );
    assert_eq!(
        shared.list_sessions(&record.target.endpoint).await.unwrap(),
        vec![record.clone()]
    );
    assert!(
        !shared
            .managed_session_read_denied(&record.target)
            .await
            .unwrap()
    );
    assert_eq!(
        shared
            .provider_registration_state(&record.target)
            .await
            .unwrap(),
        Some(ProviderRegistrationState::Legacy)
    );
    record.target.endpoint.endpoint_id = "unknown-local".to_owned().try_into().unwrap();
    assert_eq!(
        shared.lock().await.record_session(&record).await,
        Err(SessionStoreError::InvalidRecord)
    );
}

#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Assertions check the stored account while fixture errors propagate."
)]
async fn saved_session_path_keeps_the_account_across_every_first_insert_and_reopen() -> TestResult {
    use sqlx::Connection;
    use switchboard_session_store_contracts::{RecordedAccountProfileId, SavedSessionPath};
    let profile =
        RecordedAccountProfileId::try_from("019abcde-f001-7a23-8b45-6789abcdef31".to_owned())?;
    for first in ["launch", "record", "settlement"] {
        let root = tempfile::tempdir()?;
        let path = root.path().join("provider.sqlite");
        let mut store = ProviderOperationStore::open(&path).await?;
        let mut record = managed_session_record()?;
        record.account_profile_id = Some(profile);
        let target = &record.target;
        assert_eq!(store.saved_session_path(target).await?, None);
        let writes = store.session_row_writes();
        let before = writes.load(std::sync::atomic::Ordering::Relaxed);
        assert!(store.list_sessions(&target.endpoint).await?.is_empty());
        if first == "launch" {
            store
                .record_provider_launch(
                    &record,
                    &registration_attachment()?,
                    &registration_launch(StoredHarness::Claude),
                )
                .await?;
        } else if first == "record" {
            store.record_session(&record).await?;
        } else {
            let mut admission = crate::write_fixture::prompt_admission(target, 42);
            admission.operation_kind = ProviderOperationKind::ConversationCreate;
            let id = admission.operation_id.clone();
            store
                .admit_with_target(admission, None, Some(2), None, || true)
                .await?;
            // Fail the unregistered create's first save, then let settlement insert.
            let mut raw = sqlx::SqliteConnection::connect_with(
                &sqlx::sqlite::SqliteConnectOptions::new().filename(&path),
            )
            .await?;
            sqlx::query("CREATE TRIGGER refuse_first BEFORE INSERT ON provider_session_records BEGIN SELECT RAISE(ABORT,'fixture first insert'); END").execute(&mut raw).await?;
            assert!(store.record_session(&record).await.is_err());
            assert_eq!(store.saved_session_path(target).await?, None);
            sqlx::query("DROP TRIGGER refuse_first")
                .execute(&mut raw)
                .await?;
            raw.close().await?;
            store.settle_session_operation(&id, &record).await?;
        }
        assert!(writes.load(std::sync::atomic::Ordering::Relaxed) > before);
        // No creation ticket has had a chance to pin the account.
        store.close().await?;
        let mut store = ProviderOperationStore::open(&path).await?;
        assert_eq!(
            store.saved_session_path(target).await?,
            Some(SavedSessionPath::Account(profile))
        );
        if first == "launch" {
            store
                .save_provider_registration(
                    target,
                    &registration_attachment()?,
                    &ProviderSessionBinding::new("019abcde-f001-7a23-8b45-6789abcdef25".parse()?),
                    20,
                )
                .await?;
        } else {
            let mut update = record.clone();
            update.account_profile_id = None;
            store.record_session(&update).await?;
            update.account_profile_id = Some(
                "019abcde-f001-7a23-8b45-6789abcdef32"
                    .to_owned()
                    .try_into()?,
            );
            store.record_session(&update).await?;
        }
        assert_eq!(
            store
                .session_record(target)
                .await?
                .ok_or("missing session")?
                .account_profile_id,
            Some(profile)
        );
        let listed = store.list_sessions(&target.endpoint).await?;
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].account_profile_id, Some(profile));
        store.close().await?;
    }
    Ok(())
}

#[tokio::test]
async fn a_close_before_load_settlement_rejects_the_stale_write_atomically() {
    use switchboard_session_store_contracts::SessionDesiredState;
    let root = tempfile::tempdir().unwrap();
    let mut store = ProviderOperationStore::open(&root.path().join("operations.sqlite"))
        .await
        .unwrap();
    let record = managed_session_record().unwrap();
    store.record_session(&record).await.unwrap();
    let mut admission = crate::write_fixture::prompt_admission(&record.target, 1);
    admission.operation_kind = ProviderOperationKind::ConversationLoad;
    let id = admission.operation_id.clone();
    store
        .admit_with_target(admission, Some(&record.target), Some(11), None, || true)
        .await
        .unwrap()
        .unwrap();
    let dispatch = store.inspect(&id).await.unwrap().unwrap();
    let mut commits = store.subscribe_commits();
    let shared = SharedSessionStore::new(Arc::new(Mutex::new(store)));
    let mut guard = shared.lock().await;
    let closed = SessionDesiredState::Closed { closed_at_ms: 12 };
    assert!(
        guard
            .set_session_desired_state(&record.target, closed, 12)
            .await
            .unwrap()
    );
    assert!(commits.has_changed().unwrap());
    commits.borrow_and_update();
    assert!(
        guard
            .set_session_desired_state(&record.target, closed, 13)
            .await
            .unwrap()
    );
    assert!(guard.settle_session_operation(&id, &record).await.is_err());
    assert_eq!(guard.inspect(&id).await.unwrap(), Some(dispatch));
    assert!(!commits.has_changed().unwrap());
    drop(guard);
    assert_eq!(
        shared
            .session_desired_state_by_id(&"managed".parse().unwrap())
            .await
            .unwrap(),
        Some(closed)
    );
    let mut guard = shared.lock().await;
    assert!(
        guard
            .set_session_desired_state(&record.target, SessionDesiredState::Open, 14)
            .await
            .unwrap()
    );
    guard.settle_session_operation(&id, &record).await.unwrap();
    assert_eq!(
        guard.inspect(&id).await.unwrap().unwrap().stage,
        ProviderOperationStage::Terminal
    );
}
