use super::*;
use crate::{CREDENTIALS_DATABASE, StoredCredentialHarness};

#[derive(Clone, Copy, Debug)]
enum CredentialWrite {
    Save,
    ReplaceRecovery,
    UpsertAuthorized,
    Close,
    DeleteByCentralId,
    DeleteByAgentId,
}

impl CredentialWrite {
    async fn apply(
        self,
        store: &mut CredentialsStore,
        write: &SessionCredentialWrite,
    ) -> Result<(), SessionCredentialStoreError> {
        match self {
            Self::Save => store.save_session_credential(write, 20).await?,
            Self::ReplaceRecovery => {
                store
                    .replace_unconfirmed_recovery_credential(write, 20)
                    .await?;
            }
            Self::UpsertAuthorized => {
                store
                    .upsert_authorized_session_credential(write, 20)
                    .await?;
            }
            Self::Close => {
                store
                    .set_session_desired_state(
                        write.central_session_id(),
                        1,
                        crate::StoredCredentialState::Closed { closed_at_ms: 20 },
                        20,
                    )
                    .await?;
            }
            Self::DeleteByCentralId => {
                store
                    .delete_session_credential(write.central_session_id())
                    .await?;
            }
            Self::DeleteByAgentId => {
                store
                    .delete_session_credential_by_agent_session_id(write.agent_session_id())
                    .await?;
            }
        }
        Ok(())
    }
}

fn session_credential_write() -> SessionCredentialWrite {
    SessionCredentialWrite::new(
        "019abcde-f001-7a23-8b45-6789abcdef25".parse().unwrap(),
        "019abcde-f001-7a23-8b45-6789abcdef21".parse().unwrap(),
        "019abcde-f001-7a23-8b45-6789abcdef22".into(),
        "019abcde-f001-7a23-8b45-6789abcdef23".into(),
        "019abcde-f001-7a23-8b45-6789abcdef24".parse().unwrap(),
        StoredCredentialHarness::Claude,
        "019abcde-f001-7a23-8b45-6789abcdef20".into(),
        "claude-local".into(),
        "commit-failure".parse().unwrap(),
        vec![1, 2, 3],
    )
    .unwrap()
}

#[tokio::test]
async fn credential_writes_signal_on_failed_commit_but_not_failed_statement() {
    for case in [
        CredentialWrite::Save,
        CredentialWrite::ReplaceRecovery,
        CredentialWrite::UpsertAuthorized,
        CredentialWrite::Close,
        CredentialWrite::DeleteByCentralId,
        CredentialWrite::DeleteByAgentId,
    ] {
        let root = tempfile::tempdir().unwrap();
        let mut store = CredentialsStore::open(&root.path().join(CREDENTIALS_DATABASE))
            .await
            .unwrap();
        let original = session_credential_write();
        if !matches!(case, CredentialWrite::Save) {
            store.save_session_credential(&original, 10).await.unwrap();
        }
        let write = original.with_attachment_generation(2).unwrap();
        let before = store
            .lookup_session_credential_by_central_id(write.central_session_id())
            .await
            .unwrap();

        // Each trigger references the same absent credential. The extra trigger
        // first aborts the statement, then removing it lets the failure reach COMMIT.
        sqlx::raw_sql(
            "CREATE TABLE missing_credential (
                id TEXT PRIMARY KEY REFERENCES session_credentials(central_session_id)
                    DEFERRABLE INITIALLY DEFERRED
             );
             CREATE TRIGGER fail_save AFTER INSERT ON session_credentials BEGIN
                INSERT INTO missing_credential VALUES ('019abcde-f001-7a23-8b45-6789abcdef26');
             END;
             CREATE TRIGGER fail_update AFTER UPDATE ON session_credentials BEGIN
                INSERT INTO missing_credential VALUES ('019abcde-f001-7a23-8b45-6789abcdef26');
             END;
             CREATE TRIGGER fail_delete AFTER DELETE ON session_credentials BEGIN
                INSERT INTO missing_credential VALUES ('019abcde-f001-7a23-8b45-6789abcdef26');
             END;
             CREATE TRIGGER fail_statement BEFORE INSERT ON missing_credential BEGIN
                SELECT RAISE(ABORT, 'credential statement refused');
             END;",
        )
        .execute(store.connection_mut().await.unwrap())
        .await
        .unwrap();

        let commits = store.subscribe_commits();
        let early = Box::pin(case.apply(&mut store, &write)).await.unwrap_err();
        assert!(
            matches!(&early, SessionCredentialStoreError::Database(sqlx::Error::Database(error))
            if error.message() == "credential statement refused"),
            "{case:?}: {early:?}"
        );
        assert!(
            !commits.has_changed().unwrap(),
            "{case:?} signalled before COMMIT"
        );

        sqlx::query("DROP TRIGGER fail_statement")
            .execute(store.connection_mut().await.unwrap())
            .await
            .unwrap();
        let revision = *commits.borrow();
        let late = Box::pin(case.apply(&mut store, &write)).await.unwrap_err();
        assert!(
            matches!(&late, SessionCredentialStoreError::Database(sqlx::Error::Database(error))
            if error.is_foreign_key_violation()),
            "{case:?}: {late:?}"
        );
        assert!(
            commits.has_changed().unwrap(),
            "{case:?} missed the COMMIT failure"
        );
        assert_eq!(*commits.borrow(), revision + 1, "{case:?}");
        let after = store
            .lookup_session_credential_by_central_id(write.central_session_id())
            .await
            .unwrap();
        assert_eq!(after, before, "{case:?} must roll back");

        // A successful retry still gets exactly the transaction's own signal.
        sqlx::raw_sql(
            "DROP TRIGGER fail_save; DROP TRIGGER fail_update; DROP TRIGGER fail_delete;",
        )
        .execute(store.connection_mut().await.unwrap())
        .await
        .unwrap();
        let retry = store.subscribe_commits();
        let revision = *retry.borrow();
        Box::pin(case.apply(&mut store, &write)).await.unwrap();
        assert_eq!(*retry.borrow(), revision + 1, "{case:?} successful retry");
    }
}

#[tokio::test]
async fn failure_counting_changes_before_commit_does_not_signal() {
    let mut connection = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    let commits = CommitSignal::new();
    let observed = commits.subscribe();
    let mut transaction = SignaledTransaction::counting(
        connection.begin().await.unwrap(),
        |connection| {
            Box::pin(async move {
                let changes = sqlite_storage_maintenance::sqlite_total_changes(connection).await?;
                if changes == 0 {
                    Ok(changes)
                } else {
                    Err(sqlx::Error::RowNotFound)
                }
            })
        },
        &commits,
    )
    .await
    .unwrap();
    sqlx::raw_sql(
        "CREATE TABLE changed_rows (id INTEGER PRIMARY KEY); INSERT INTO changed_rows VALUES (1);",
    )
    .execute(&mut *transaction)
    .await
    .unwrap();

    let result = CredentialsStore::commit_session_credential(transaction, &commits).await;
    assert!(matches!(result, Err(sqlx::Error::RowNotFound)));
    assert!(!observed.has_changed().unwrap());
}

#[path = "credential_state_cost_test.rs"]
mod credential_state_cost;
