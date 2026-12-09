//! Approved empty-start schemas, executed by each host's stock SQLx migrator.

pub fn central_migrator() -> sqlx::migrate::Migrator {
    let production = sqlx::migrate!("migrations/central");
    #[cfg(not(feature = "test-support"))]
    return production;
    #[cfg(feature = "test-support")]
    {
        use sqlx_core::{
            migrate::{Migration, MigrationType, Migrator},
            sql_str::SqlStr,
        };
        let mut migrations = production.iter().cloned().collect::<Vec<_>>();
        let version = migrations
            .iter()
            .map(|migration| migration.version)
            .max()
            .unwrap_or(0)
            + 1;
        // Fresh test stores use the same registry as the test-support runtime.
        // Production history is unchanged; the two probe tables are fixtures.
        migrations.push(Migration::new(
            version,
            "engine probe fixture".into(),
            MigrationType::Simple,
            SqlStr::from_static(include_str!(
                "../tests/fixtures/engine_migrations/0001_engine_probe.sql"
            )),
            false,
        ));
        Migrator::with_migrations(migrations)
    }
}
pub fn workspace_migrator() -> sqlx::migrate::Migrator {
    sqlx::migrate!("migrations/workspace")
}

/// Separate restore-domain KEK ledger schema (Tokio `kek_ledger.sqlite` and
/// Cloudflare `KekLedgerObject`).
pub fn kek_ledger_migrator() -> sqlx::migrate::Migrator {
    sqlx::migrate!("migrations/kek_ledger")
}

/// Extends a business schema with a deliberately failing upgrade for real-store tests.
#[cfg(feature = "test-support")]
pub fn failing_upgrade(original: sqlx::migrate::Migrator) -> sqlx::migrate::Migrator {
    use sqlx_core::{
        migrate::{Migration, MigrationType, Migrator},
        sql_str::SqlStr,
    };
    let mut migrations = original.iter().cloned().collect::<Vec<_>>();
    let next_version = migrations
        .iter()
        .map(|migration| migration.version)
        .max()
        .unwrap_or(0)
        .saturating_add(1);
    migrations.push(Migration::new(next_version,"fixture failing upgrade".into(),MigrationType::Simple,SqlStr::from_static("CREATE TABLE rollback_probe (probe_id TEXT PRIMARY KEY,created_at TEXT NOT NULL,updated_at TEXT NOT NULL); INSERT INTO missing_migration_fixture_table VALUES (1);"),false));
    Migrator::with_migrations(migrations)
}

/// The production Central history before `workspace_members`: 0001..=0027.
/// Real-store tests open it, seed [`SEED_WORKSPACES_BEFORE_MEMBERS`], then
/// reopen with [`central_migrator`] (`workspace-collaboration/DEL-04` V6).
#[cfg(feature = "test-support")]
pub fn before_workspace_members_migrator() -> sqlx::migrate::Migrator {
    sqlx_core::migrate::Migrator::with_migrations(
        sqlx::migrate!("migrations/central")
            .iter()
            .filter(|migration| migration.version <= LAST_VERSION_BEFORE_MEMBERS)
            .cloned()
            .collect(),
    )
}

/// The last production migration before 0028 adds workspace membership.
#[cfg(feature = "test-support")]
pub const LAST_VERSION_BEFORE_MEMBERS: i64 = 27;

/// The workspaces [`SEED_WORKSPACES_BEFORE_MEMBERS`] creates, in id order.
#[cfg(feature = "test-support")]
pub const WORKSPACES_BEFORE_MEMBERS: [&str; 2] = [
    "019f0000-0000-7000-8000-00000000a281",
    "019f0000-0000-7000-8000-00000000a282",
];

/// Two active workspaces as a 0001..=0027 Central stored them: directory
/// rows only, since no membership existed yet. One statement, two rows.
#[cfg(feature = "test-support")]
pub const SEED_WORKSPACES_BEFORE_MEMBERS: &str = "INSERT INTO directory_workspaces (workspace_id,name,state,created_at,updated_at) VALUES ('019f0000-0000-7000-8000-00000000a281','Release','active','2030-03-17T17:00:00.000Z','2030-03-17T17:00:00.000Z'),('019f0000-0000-7000-8000-00000000a282','Research','active','2030-03-17T17:00:00.000Z','2030-03-17T17:00:00.000Z')";

#[cfg(test)]
#[path = "workspace_migrations_test.rs"]
mod tests;
