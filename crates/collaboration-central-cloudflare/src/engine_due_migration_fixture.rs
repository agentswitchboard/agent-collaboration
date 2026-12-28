use crate::statement_store::{self, AlarmPolicy};
use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, ReadOutcome, RowExpectation, Statement,
    StatementBatch,
};
use collaboration_central_conformance::open_notice_fixtures as notices;
use serde::{Deserialize, Serialize};
use sqlx_core::migrate::{Migration, MigrationType, Migrator};
use sqlx_core::sql_str::SqlStr;
use sqlx_durable_object::DoConnection;
use std::sync::Arc;

const OLD_FIXTURE: &str =
    include_str!("../../fleet-storage-schema/tests/fixtures/main_engine_probe_migration.sql");
const STAMP: &str = "INSERT INTO signin_organization_identity VALUES ('01890f2e-7b4c-7cc0-98c4-000000000021','fixture',1,1)";
const WAKE: &str = "INSERT INTO automation_wakes(wake_id,target,due_at,text,state,created_at,updated_at) VALUES ('01890f2e-7b4c-7cc0-98c4-000000000022','target','1970-01-01T00:05:00.000Z','wake','active','1970-01-01T00:00:00.000Z','1970-01-01T00:00:00.000Z')";
const LEGACY_AUDIT: &str = "INSERT INTO signin_change_records(id,request_id,kind,origin,target_id,created_at,updated_at) VALUES ('01890f2e-7b4c-7cc0-98c4-000000000023','audit-before-upgrade','workspaceCreated','automatic','019f0000-0000-7000-8000-00000000bc03',1000,1000)";

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum MigrationCommand {
    SeedMain,
    SeedOldFixture,
    SeedBeforeAllowanceAudit,
    /// 0001..=0027 with two workspaces and no membership (DEL-04 V6).
    SeedBeforeWorkspaceMembers,
    SeedBeforeOpenNoticeIndexes,
    SeedReleaseDue,
    UpgradeOpenNoticeIndexes,
    SeedDueViews,
    UpgradeDueViews,
    SeedCurrent,
    Inspect,
    Reset,
}

#[derive(Serialize)]
pub(super) struct Snapshot {
    ledger: ReadOutcome,
    #[serde(skip_serializing_if = "Option::is_none")]
    production_history: Option<ReadOutcome>,
    views: ReadOutcome,
    alarm: Option<[Option<i64>; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    open_notices: Option<ReadOutcome>,
}

pub(super) async fn run(
    connection: &DoConnection,
    command: MigrationCommand,
) -> Result<Snapshot, String> {
    let maximum_version = match command {
        MigrationCommand::SeedMain | MigrationCommand::SeedOldFixture => Some(4),
        MigrationCommand::SeedBeforeAllowanceAudit
        | MigrationCommand::SeedDueViews
        | MigrationCommand::UpgradeDueViews => Some(7),
        MigrationCommand::SeedBeforeWorkspaceMembers => {
            Some(fleet_storage_schema::workspace_migrations::LAST_VERSION_BEFORE_MEMBERS)
        }
        MigrationCommand::SeedBeforeOpenNoticeIndexes => Some(38),
        MigrationCommand::SeedReleaseDue => Some(37),
        MigrationCommand::SeedCurrent | MigrationCommand::UpgradeOpenNoticeIndexes => {
            Some(i64::MAX)
        }
        MigrationCommand::Inspect | MigrationCommand::Reset => None,
    };
    if let Some(maximum_version) = maximum_version {
        let mut migrations: Vec<_> = fleet_storage_schema::workspace_migrations::central_migrator()
            .iter()
            .filter(|migration| {
                migration.description != "engine probe fixture"
                    && migration.version <= maximum_version
            })
            .cloned()
            .collect();
        if matches!(command, MigrationCommand::SeedOldFixture) {
            migrations.push(Migration::new(
                5,
                "engine probe fixture".into(),
                MigrationType::Simple,
                SqlStr::from_static(OLD_FIXTURE),
                false,
            ));
        }
        statement_store::migrate(connection, Arc::new(Migrator::with_migrations(migrations)))
            .await
            .map_err(|failure| failure.to_string())?;
        if !matches!(
            command,
            MigrationCommand::UpgradeDueViews
                | MigrationCommand::SeedCurrent
                | MigrationCommand::UpgradeOpenNoticeIndexes
        ) {
            let seed_statements: &[(&'static str, u64)] = match command {
                MigrationCommand::SeedReleaseDue => &[
                    (STAMP, 1),
                    (
                        collaboration_central_conformance::due_drain_scenarios::SEED_RELEASE_DUE,
                        26,
                    ),
                ],
                MigrationCommand::SeedBeforeOpenNoticeIndexes => &[
                    (STAMP, 1),
                    (notices::OPEN_WINDOW, 1),
                    (notices::OPEN_ITEM, 1),
                    (notices::DUE_ENTRY, 1),
                    (notices::WAITING, 1),
                ],
                MigrationCommand::SeedBeforeAllowanceAudit => &[(LEGACY_AUDIT, 1)],
                MigrationCommand::SeedBeforeWorkspaceMembers => &[(
                    fleet_storage_schema::workspace_migrations::SEED_WORKSPACES_BEFORE_MEMBERS,
                    2,
                )],
                _ => &[(STAMP, 1), (WAKE, 1)],
            };
            let batch = StatementBatch {
                statements: seed_statements
                    .iter()
                    .copied()
                    .map(|(sql, rows)| GuardedStatement {
                        statement: Statement { sql, args: vec![] },
                        expect: RowExpectation::Exactly(rows),
                    })
                    .collect(),
                alarm: AlarmUpdate::Unchanged,
            };
            match statement_store::run_batch(connection, batch.into(), AlarmPolicy::Ignore).await {
                Ok(BatchOutcome::Applied { .. }) => {}
                outcome => return Err(format!("unexpected fixture apply result: {outcome:?}")),
            }
        }
    }
    let ledger = read(
        connection,
        "SELECT version, hex(checksum) FROM _sqlx_migrations ORDER BY version",
    )
    .await?;
    let production_history = if matches!(command, MigrationCommand::SeedCurrent) {
        Some(read(
            connection,
            "SELECT version,description,installed_on,success,hex(checksum) AS checksum,execution_time FROM _sqlx_migrations ORDER BY version",
        ).await?)
    } else {
        None
    };
    let views = read(
        connection,
        "SELECT name, sql FROM sqlite_schema WHERE type='view' ORDER BY name",
    )
    .await?;
    let open_notices = if matches!(
        command,
        MigrationCommand::SeedBeforeOpenNoticeIndexes | MigrationCommand::UpgradeOpenNoticeIndexes
    ) {
        Some(read(connection, notices::OPEN_ROWS).await?)
    } else {
        None
    };
    let alarm = if matches!(command, MigrationCommand::UpgradeOpenNoticeIndexes) {
        let times = statement_store::engine_alarm_inputs(connection)
            .await
            .map_err(|failure| failure.to_string())?;
        Some([times.earliest_on_grid_due_unix_millis, None::<i64>])
    } else if views.rows.is_empty() {
        None
    } else {
        use central_storage::SqlValue;
        let outcome = read(
            connection,
            include_str!("../../fleet-engine/src/queries/read_alarm_inputs.sql"),
        )
        .await?;
        let [row] = outcome.rows.as_slice() else {
            return Err("expected one historical alarm row".into());
        };
        let [grid, legacy] = row.as_slice() else {
            return Err("expected two historical alarm inputs".into());
        };
        let due = |cell: &SqlValue| match cell {
            SqlValue::Integer(value) => Ok(Some(value.get())),
            SqlValue::Null => Ok(None),
            _ => Err("invalid historical alarm input".to_owned()),
        };
        Some([due(grid)?, due(legacy)?])
    };
    Ok(Snapshot {
        open_notices,
        ledger,
        production_history,
        views,
        alarm,
    })
}

async fn read(connection: &DoConnection, sql: &'static str) -> Result<ReadOutcome, String> {
    statement_store::read(connection, Statement { sql, args: vec![] }.into())
        .await
        .map_err(|failure| format!("{failure:?}"))
}
