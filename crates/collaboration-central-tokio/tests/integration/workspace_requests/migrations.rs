use super::*;
use collaboration_central_core::storage_conformance;
use collaboration_central_tokio::ObjectStorage;
use fleet_storage_schema::workspace_migrations;

#[path = "approval_provenance_upgrade.rs"]
mod approval_provenance_upgrade;

#[tokio::test]
async fn business_migration_upgrade_failure_rolls_back_both_real_owners_and_all_history_columns() {
    let f = Fixture::new().await;
    f.area(880).await;
    f.host.close().await;
    let cases = [
        (
            f.root
                .path()
                .join("central")
                .join(format!("{}.sqlite", f.caller.organization_id().as_str())),
            workspace_migrations::central_migrator as fn() -> sqlx::migrate::Migrator,
            // The production catalog and the test-only Engine probe fixture.
            workspace_migrations::central_migrator().iter().count(),
        ),
        (
            f.root
                .path()
                .join("workspace-stores")
                .join(format!("{}.sqlite", f.workspace)),
            workspace_migrations::workspace_migrator as fn() -> sqlx::migrate::Migrator,
            workspace_migrations::workspace_migrator().iter().count(),
        ),
    ];
    for (path, migrator, expected_count) in cases {
        let owner = ObjectStorage::new(path.clone(), Arc::new(migrator()));
        let before = owner
            .read(storage_conformance::list_applied_migrations())
            .await
            .unwrap();
        assert_eq!(
            before.columns,
            [
                "version",
                "description",
                "installed_on",
                "success",
                "checksum",
                "execution_time"
            ]
        );
        assert_eq!(before.rows.len(), expected_count);
        collaboration_central_conformance::workspace_schema_fixture::check_applied_migrations(
            &before,
            migrator().iter().map(|migration| {
                (
                    migration.version,
                    migration.description.as_ref(),
                    migration.checksum.as_ref(),
                )
            }),
        )
        .unwrap();
        owner.close().await;
        let failing = ObjectStorage::new(
            path.clone(),
            Arc::new(workspace_migrations::failing_upgrade(migrator())),
        );
        assert_eq!(
            failing.read(storage_conformance::list_tables()).await,
            Err(central_storage::StoreFailure::Unavailable)
        );
        failing.close().await;
        let reopened = ObjectStorage::new(path, Arc::new(migrator()));
        assert_eq!(
            reopened
                .read(storage_conformance::list_applied_migrations())
                .await
                .unwrap(),
            before
        );
        let tables = reopened
            .read(storage_conformance::list_tables())
            .await
            .unwrap();
        assert!(
            !tables
                .rows
                .iter()
                .any(|row| row[0] == text("rollback_probe"))
        );
        assert!(!tables.rows.iter().any(|row| row[0] == text("operations")
            || row[0] == text("journal")
            || row[0] == text("widgets")));
        reopened.close().await;
    }
}

#[path = "workspace_positions_upgrade.rs"]
mod workspace_positions_upgrade;
