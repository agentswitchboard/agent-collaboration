use std::error::Error;

use sqlx::{
    Connection, SqliteConnection,
    sqlite::{SqliteConnectOptions, SqliteJournalMode},
};

use super::{
    PROVIDER_OPERATION_RETENTION_MONTHS, ProviderOperationStore,
    provider_operation_retention_cutoff_ms,
};

#[test]
fn provider_operation_retention_defaults_to_two_calendar_months_and_keeps_day_override()
-> Result<(), Box<dyn Error>> {
    let now = chrono::DateTime::parse_from_rfc3339("2026-10-31T12:30:00Z")?.timestamp_millis();
    let default_cutoff = provider_operation_retention_cutoff_ms(now, None)?;
    let expected_default =
        chrono::DateTime::parse_from_rfc3339("2026-08-31T12:30:00Z")?.timestamp_millis();
    if PROVIDER_OPERATION_RETENTION_MONTHS != 2 {
        return Err(format!(
            "provider operation retention months was {PROVIDER_OPERATION_RETENTION_MONTHS}; expected 2"
        )
        .into());
    }
    if default_cutoff != expected_default {
        return Err(format!(
            "default retention cutoff was {default_cutoff}; expected {expected_default}"
        )
        .into());
    }

    let override_days = std::num::NonZeroU32::new(7).ok_or("positive fixture")?;
    let override_cutoff = provider_operation_retention_cutoff_ms(now, Some(override_days))?;
    let expected_override =
        chrono::DateTime::parse_from_rfc3339("2026-10-24T12:30:00Z")?.timestamp_millis();
    if override_cutoff != expected_override {
        return Err(format!(
            "day override cutoff was {override_cutoff}; expected {expected_override}"
        )
        .into());
    }
    Ok(())
}

#[tokio::test]
async fn new_provider_operation_database_uses_incremental_auto_vacuum() -> Result<(), Box<dyn Error>>
{
    let directory = tempfile::tempdir()?;
    let database_path = directory.path().join("provider-operations.sqlite");
    let mut store = ProviderOperationStore::open(&database_path).await?;

    let mode: i64 = sqlx::query_scalar("PRAGMA auto_vacuum")
        .fetch_one(store.connection_mut().await.unwrap())
        .await?;
    let journal_mode: String = sqlx::query_scalar("PRAGMA journal_mode")
        .fetch_one(store.connection_mut().await.unwrap())
        .await?;
    if mode != 2 {
        return Err(format!("expected PRAGMA auto_vacuum mode 2, got {mode}").into());
    }
    if journal_mode != "wal" {
        return Err(
            format!("provider operation journal mode was {journal_mode}; expected wal").into(),
        );
    }
    store.close().await?;
    Ok(())
}

#[tokio::test]
async fn existing_delete_mode_provider_database_reopens_in_wal_mode() -> Result<(), Box<dyn Error>>
{
    let directory = tempfile::tempdir()?;
    let database_path = directory.path().join("provider-operations.sqlite");
    ProviderOperationStore::open(&database_path)
        .await?
        .close()
        .await?;

    let mut legacy = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(&database_path)
            .journal_mode(SqliteJournalMode::Delete),
    )
    .await?;
    let legacy_mode: String = sqlx::query_scalar("PRAGMA journal_mode")
        .fetch_one(&mut legacy)
        .await?;
    legacy.close().await?;
    if legacy_mode != "delete" {
        return Err(format!(
            "legacy provider operation journal mode was {legacy_mode}; expected delete"
        )
        .into());
    }

    let mut store = ProviderOperationStore::open(&database_path).await?;
    let journal_mode: String = sqlx::query_scalar("PRAGMA journal_mode")
        .fetch_one(store.connection_mut().await.unwrap())
        .await?;
    if journal_mode != "wal" {
        return Err(format!(
            "reopened provider operation journal mode was {journal_mode}; expected wal"
        )
        .into());
    }
    store.close().await?;
    Ok(())
}

#[tokio::test]
async fn offline_binding_accepts_only_targeted_close_and_reopen_across_restart() {
    use super::{
        ConversationBindingIdentity, ProviderOperationAdmission, ProviderOperationAdmissionResult,
        ProviderOperationKind, ProviderOperationStoreError, SessionRef,
    };
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("operations.sqlite");
    let mut store = ProviderOperationStore::open(&path).await.unwrap();
    let target: SessionRef = serde_json::from_value(serde_json::json!({
        "endpoint":{"serviceId":"019abcde-f001-7a23-8b45-6789abcdef20","endpointId":"codex-local"},
        "sessionId":"offline"
    }))
    .unwrap();
    let mut wrong = target.clone();
    wrong.endpoint.endpoint_id = "claude-local".to_owned().try_into().unwrap();
    let saved = ConversationBindingIdentity::SavedSession {
        endpoint: target.endpoint.clone(),
    };
    let live = crate::write_fixture::prompt_admission(&wrong, 7).binding;
    let runtime = live.external_provider().unwrap();
    let operation = |kind, index: u32| ProviderOperationAdmission {
        operation_id: format!("019abcde-f001-7a23-8b45-{index:012x}")
            .try_into()
            .unwrap(),
        operation_kind: kind,
        binding: saved.clone(),
        admitted_at_ms: 10,
    };
    for kind in [
        ProviderOperationKind::ConversationCreate,
        ProviderOperationKind::ConversationLoad,
        ProviderOperationKind::ConversationResume,
        ProviderOperationKind::ConversationPrompt,
        ProviderOperationKind::ConversationCancel,
    ] {
        assert!(matches!(
            store
                .admit_with_target(operation(kind, 1), Some(&target), None, None, || true)
                .await,
            Err(ProviderOperationStoreError::InvalidRecord)
        ));
    }
    for admission in [
        operation(ProviderOperationKind::ConversationClose, 1),
        operation(ProviderOperationKind::ConversationReopen, 2),
    ] {
        for invalid in [None, Some(&wrong)] {
            assert!(matches!(
                store
                    .admit_with_target(admission.clone(), invalid, None, None, || true)
                    .await,
                Err(ProviderOperationStoreError::InvalidRecord)
            ));
        }
        let id = admission.operation_id.clone();
        assert!(store.inspect(&id).await.unwrap().is_none());
        let Some(ProviderOperationAdmissionResult::Admitted(original)) = store
            .admit_with_target(admission.clone(), Some(&target), Some(11), None, || true)
            .await
            .unwrap()
        else {
            panic!("valid offline admission refused");
        };
        store.close().await.unwrap();
        store = ProviderOperationStore::open(&path).await.unwrap();
        assert_eq!(store.inspect(&id).await.unwrap(), Some(original.clone()));
        assert!(
            store
                .stored_uncertain_operations(runtime)
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            store
                .admit_with_target(admission, Some(&target), Some(12), None, || true)
                .await
                .unwrap(),
            Some(ProviderOperationAdmissionResult::Existing(original))
        );
        for damage in [
            "UPDATE provider_operations SET target_service_id=NULL,target_endpoint_id=NULL,target_session_id=NULL WHERE operation_id=?",
            "UPDATE provider_operations SET target_endpoint_id='claude-local' WHERE operation_id=?",
            "UPDATE provider_operations SET target_service_id='019abcde-f001-7a23-8b45-6789abcdef21' WHERE operation_id=?",
            "UPDATE provider_operations SET operation_kind='conversationPrompt' WHERE operation_id=?",
        ] {
            sqlx::query("SAVEPOINT invalid_binding")
                .execute(store.connection_mut().await.unwrap())
                .await
                .unwrap();
            sqlx::query(damage)
                .bind(id.as_str())
                .execute(store.connection_mut().await.unwrap())
                .await
                .unwrap();
            assert!(
                matches!(
                    store.inspect(&id).await,
                    Err(ProviderOperationStoreError::InvalidRecord)
                ),
                "{damage}"
            );
            assert!(
                matches!(
                    store.stored_uncertain_operations(runtime).await,
                    Err(ProviderOperationStoreError::InvalidRecord)
                ),
                "{damage}"
            );
            sqlx::query("ROLLBACK TO invalid_binding")
                .execute(store.connection_mut().await.unwrap())
                .await
                .unwrap();
            sqlx::query("RELEASE invalid_binding")
                .execute(store.connection_mut().await.unwrap())
                .await
                .unwrap();
        }
    }
}

impl ProviderOperationStore {
    pub(crate) async fn force_full_on(&mut self, action: &'static str) {
        let db = self.connection_mut().await.unwrap();
        self.page_limit = Some(
            sqlite_storage_maintenance::full_disk_fixture::cap_write(db, action)
                .await
                .unwrap(),
        );
    }

    pub(crate) async fn release_full_disk(&mut self) {
        self.page_limit = None;
        let db = self.connection_mut().await.unwrap();
        sqlite_storage_maintenance::full_disk_fixture::lift_cap_and_check_rollback(db)
            .await
            .unwrap();
    }
}
