use super::*;

use collaboration_central_core::organization_roster::{
    OrganizationRosterPort, OrganizationRosterRecorder,
};
use fleet_storage_schema::workspace_migrations::before_organization_roster_migrator;
use sqlx::{Connection, SqliteConnection, migrate::MigrateError, sqlite::SqliteConnectOptions};

pub(super) fn assert_history(history: &central_storage::ReadOutcome, versions: usize) {
    use fleet_storage_schema::workspace_migrations::kek_ledger_migrator;
    let source = kek_ledger_migrator();
    assert_eq!(history.rows.len(), versions);
    let checked =
        collaboration_central_conformance::workspace_schema_fixture::check_applied_migrations(
            history,
            source
                .iter()
                .take(versions)
                .map(|m| (m.version, m.description.as_ref(), m.checksum.as_ref())),
        );
    assert_eq!(checked, Ok(()));
}

#[tokio::test]
async fn v1_ledger_survives_expand_and_a_rollback_that_knows_both_migrations() {
    let root = TempDir::new().unwrap();
    let options = SqliteConnectOptions::new()
        .filename(root.path().join("kek_ledger.sqlite"))
        .create_if_missing(true);
    let mut db = SqliteConnection::connect_with(&options).await.unwrap();
    let options = options.create_if_missing(false);
    let v1 = before_organization_roster_migrator();
    v1.run(&mut db).await.unwrap();
    let seed = "2030-01-01T00:00:00.000Z";
    sqlx::query("INSERT INTO kek_ledger_floor (id,singleton_slot,write_floor_generation,created_at,updated_at) VALUES (?, 'global', 2, ?, ?)")
        .bind(org_id("71").as_str()).bind(seed).bind(seed).execute(&mut db).await.unwrap();
    sqlx::query("INSERT INTO kek_generation_reservations (id,kek_generation,reservations_committed,created_at,updated_at) VALUES (?, 2, 7, ?, ?)")
        .bind(org_id("72").as_str()).bind(seed).bind(seed).execute(&mut db).await.unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT version FROM _sqlx_migrations")
            .fetch_all(&mut db)
            .await
            .unwrap(),
        [1]
    );
    db.close().await.unwrap();

    let clock = HeldClock::new(1_861_920_000_000);
    let org = org_id("73");
    for rollback in [false, true] {
        if rollback {
            let mut old = SqliteConnection::connect_with(&options).await.unwrap();
            assert!(matches!(
                v1.run(&mut old).await,
                Err(MigrateError::VersionMissing(2))
            ));
            old.close().await.unwrap();
        }
        // Stage 1R uses this same two-migration history on the old runtime.
        let ledger = NativeFleetRegistry::open_under_root(
            root.path(),
            Arc::new(clock.clone()),
            Arc::new(ClockIds::new(clock.clone())),
        );
        assert_eq!(ledger.write_floor().await.unwrap(), 2);
        assert_eq!(ledger.reservations_committed(2).await.unwrap(), 7);
        let rows = ledger
            .storage()
            .read(collaboration_central_core::storage_conformance::list_applied_migrations())
            .await
            .unwrap();
        assert_history(&rows, 2);
        if !rollback {
            assert!(!ledger.organization_exists(&org).await.unwrap());
            ledger.record_provisioned_organization(&org).await.unwrap();
        }
        assert!(ledger.organization_exists(&org).await.unwrap());
        ledger.close().await;
    }
}

#[tokio::test]
async fn expand_still_refuses_org_open_when_the_ledger_cannot_be_read() {
    let root = TempDir::new().unwrap();
    fs::create_dir(root.path().join("central")).unwrap();
    // A directory at the database path prevents a fresh database being created.
    fs::create_dir(root.path().join("kek_ledger.sqlite")).unwrap();
    let clock = HeldClock::new(1_861_920_000_000);
    let ids = Arc::new(ClockIds::new(clock.clone()));
    let ledger = Arc::new(NativeFleetRegistry::open_under_root(
        root.path(),
        Arc::new(clock.clone()),
        ids.clone(),
    ));
    assert!(ledger.write_floor().await.is_err());
    let org = open_tokio_org_store(
        root.path(),
        &org_id("74"),
        ledger.clone(),
        Arc::new(clock),
        ids,
    );
    assert_eq!(
        org.read(collaboration_central_core::storage_conformance::list_applied_migrations())
            .await,
        Err(central_storage::StoreFailure::Unavailable)
    );
    org.close().await;
    ledger.close().await;
}
