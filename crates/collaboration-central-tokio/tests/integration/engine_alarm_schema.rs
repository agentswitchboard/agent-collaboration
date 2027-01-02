use crate::storage_support::HeldClock;
use central_storage::{
    AlarmPublication, AlarmUpdate, BatchOutcome, EngineAlarmPlan, GuardedStatement, RowExpectation,
    SqlValue, Statement, StatementBatch,
};
use collaboration_central_tokio::ObjectStorage;
use sqlx::migrate::{Migration, MigrationType, Migrator};
use std::path::Path;
use std::sync::{Arc, Mutex};
use tracing::field::{Field, Visit};
use tracing_subscriber::{Layer, layer::SubscriberExt};

const STAMP: &str = "INSERT INTO signin_organization_identity VALUES ('01890f2e-7b4c-7cc0-98c4-000000000021','fixture',1,1)";
const WAKE: &str = "INSERT INTO automation_wakes(wake_id,target,due_at,text,state,created_at,updated_at) VALUES ('01890f2e-7b4c-7cc0-98c4-000000000022','target','1970-01-01T00:05:00.000Z','wake','active','1970-01-01T00:00:00.000Z','1970-01-01T00:00:00.000Z')";
const OLD_FIXTURE: &str =
    include_str!("../../../fleet-storage-schema/tests/fixtures/main_engine_probe_migration.sql");

fn catalog(production: bool, include_due_views: bool, include_due_table: bool) -> Migrator {
    let migrations: Vec<_> = fleet_storage_schema::workspace_migrations::central_migrator()
        .iter()
        .filter(|migration| {
            (!production || migration.description != "engine probe fixture")
                && (include_due_views || migration.version <= 4)
                && (include_due_table || migration.version <= 7)
        })
        .cloned()
        .collect();
    Migrator::with_migrations(migrations)
}

fn central(path: &Path, migrator: Migrator) -> ObjectStorage {
    ObjectStorage::new(path.to_path_buf(), Arc::new(migrator))
        .with_engine_publication(HeldClock::at(0), fleet_runtime::engine_alarm_decider())
}

fn batch(statements: &[&'static str], alarm: AlarmUpdate) -> StatementBatch {
    StatementBatch {
        statements: statements
            .iter()
            .map(|&sql| GuardedStatement {
                statement: Statement { sql, args: vec![] },
                expect: RowExpectation::Exactly(1),
            })
            .collect(),
        alarm,
    }
}

#[derive(Clone, Default)]
struct StatementTrace(Arc<Mutex<Vec<String>>>);

impl StatementTrace {
    fn drain_selects(&self) -> Vec<String> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .drain(..)
            .filter(|sql| {
                let sql = sql.trim_start();
                sql.starts_with("SELECT") || sql.starts_with("WITH ")
            })
            .collect()
    }
}

impl Visit for StatementTrace {
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "db.statement" {
            self.0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(value.to_owned());
        }
    }
    fn record_debug(&mut self, _: &Field, _: &dyn std::fmt::Debug) {}
}

impl<S: tracing::Subscriber> Layer<S> for StatementTrace {
    fn on_event(
        &self,
        event: &tracing::Event<'_>,
        _context: tracing_subscriber::layer::Context<'_, S>,
    ) {
        if event.metadata().target() == "sqlx::query" {
            event.record(&mut self.clone());
        }
    }
}

#[tokio::test]
async fn one_indexed_alarm_select_reads_its_own_write_and_clear_dispatches_none() {
    let trace = StatementTrace::default();
    tracing::subscriber::set_global_default(tracing_subscriber::registry().with(trace.clone()))
        .unwrap();
    let root = tempfile::tempdir().unwrap();
    let indexed =
        include_str!("../../../fleet-engine/src/queries/read_indexed_alarm_inputs.sql").trim();
    let presence = include_str!(
        "../../../collaboration-central-core/src/engine/queries/read_fixture_alarm_presence.sql"
    )
    .trim();
    let fixtures = include_str!(
        "../../../collaboration-central-core/src/engine/queries/read_fixture_alarm_inputs.sql"
    )
    .trim();
    for (filename, production) in [("production.sqlite", true), ("fixture.sqlite", false)] {
        let storage = central(&root.path().join(filename), catalog(production, true, true));
        let counts = storage.read(Statement {
            sql: "SELECT COUNT(*) AS allowances, (SELECT COUNT(*) FROM engine_due_entries) AS due_entries FROM login_machine_allowances",
            args: vec![],
        }).await.unwrap();
        let zero = SqlValue::Integer(0.try_into().unwrap());
        assert_eq!(counts.rows, [[zero.clone(), zero]]);
        storage
            .run_batch(batch(&[STAMP], AlarmUpdate::Unchanged))
            .await
            .unwrap();
        trace.drain_selects();
        let mut pending = batch(&[WAKE], AlarmUpdate::Engine(EngineAlarmPlan::Recompute));
        let due = fleet_runtime_ports::EngineTime::from_timestamp_millis(300_000).unwrap();
        pending
            .statements
            .push(crate::storage_support::fixture_due_item(
                fleet_engine::DueKind::WakeTimer,
                "01890f2e-7b4c-7cc0-98c4-000000000022",
                due,
                fleet_runtime_ports::EngineTime::UNIX_EPOCH,
            ));
        assert_eq!(
            storage.run_batch(pending).await.unwrap(),
            BatchOutcome::Applied {
                rows_affected: vec![1, 1],
                publication: AlarmPublication::Set {
                    unix_millis: 300_000
                }
            },
        );
        let selects = trace.drain_selects();
        let expected = if production {
            vec![indexed, presence]
        } else {
            vec![indexed, presence, fixtures]
        };
        assert_eq!(
            selects.iter().map(|sql| sql.trim()).collect::<Vec<_>>(),
            expected
        );
        assert_eq!(
            storage
                .run_batch(batch(&[], AlarmUpdate::Engine(EngineAlarmPlan::Clear)))
                .await
                .unwrap(),
            BatchOutcome::Applied {
                rows_affected: vec![],
                publication: AlarmPublication::Cleared
            },
        );
        assert!(trace.drain_selects().is_empty());
        storage.close().await;
    }
}

async fn snapshot(
    storage: &ObjectStorage,
) -> Result<Vec<Vec<SqlValue>>, central_storage::StoreFailure> {
    storage
        .read(Statement {
            sql: "SELECT version, hex(checksum) FROM _sqlx_migrations ORDER BY version",
            args: vec![],
        })
        .await
        .map(|read| read.rows)
}

#[tokio::test]
async fn production_upgrade_keeps_the_old_ledger_and_old_fixture_store_refuses_it() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("upgrade.sqlite");
    let before = central(&path, catalog(true, false, false));
    before
        .run_batch(batch(&[STAMP, WAKE], AlarmUpdate::Unchanged))
        .await
        .unwrap();
    let original = snapshot(&before).await.unwrap();
    assert_eq!(original.len(), 4);
    before.close().await;

    let upgraded = central(&path, catalog(true, true, false));
    let fresh = central(
        &root.path().join("fresh.sqlite"),
        catalog(true, true, false),
    );
    fresh
        .run_batch(batch(&[STAMP, WAKE], AlarmUpdate::Unchanged))
        .await
        .unwrap();
    let upgraded_ledger = snapshot(&upgraded).await.unwrap();
    assert_eq!(&upgraded_ledger[..original.len()], original);
    assert_eq!(upgraded_ledger, snapshot(&fresh).await.unwrap());
    for store in [&upgraded, &fresh] {
        let reference = store
            .read(Statement {
                sql: include_str!("../../../fleet-engine/src/queries/read_alarm_inputs.sql"),
                args: vec![],
            })
            .await
            .unwrap();
        assert_eq!(
            reference.rows,
            [[
                SqlValue::Integer(300_000.try_into().unwrap()),
                SqlValue::Null
            ]]
        );
        store.close().await;
    }

    let old_fixture_path = root.path().join("old-fixture.sqlite");
    let old_fixture = || {
        let mut migrations: Vec<_> = catalog(true, false, false).iter().cloned().collect();
        migrations.push(Migration::new(
            5,
            "engine probe fixture".into(),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(OLD_FIXTURE),
            false,
        ));
        Migrator::with_migrations(migrations)
    };
    let saved = central(&old_fixture_path, old_fixture());
    saved
        .run_batch(batch(&[STAMP], AlarmUpdate::Unchanged))
        .await
        .unwrap();
    let saved_ledger = snapshot(&saved).await.unwrap();
    saved.close().await;
    let incompatible = central(&old_fixture_path, catalog(true, true, false));
    assert!(
        incompatible
            .read(Statement {
                sql: "SELECT 1",
                args: vec![]
            })
            .await
            .is_err()
    );
    let reopened = central(&old_fixture_path, old_fixture());
    assert_eq!(snapshot(&reopened).await.unwrap(), saved_ledger);
    reopened.close().await;
}

#[tokio::test]
async fn open_notice_upgrade_preserves_the_window_and_its_retry() {
    use collaboration_central_conformance::open_notice_fixtures as notices;
    use fleet_runtime_ports::CentralStore as _;
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("open-notice.sqlite");
    // v0.1.254 shipped 0001..0037. The starting store also has the 0038 redemption tables.
    let through_38 = Migrator::with_migrations(
        catalog(true, true, true)
            .iter()
            .filter(|step| step.version <= 38)
            .cloned()
            .collect(),
    );
    let old = central(&path, through_38);
    let seed = batch(
        &[
            STAMP,
            notices::OPEN_WINDOW,
            notices::OPEN_ITEM,
            notices::DUE_ENTRY,
            notices::WAITING,
        ],
        AlarmUpdate::Unchanged,
    );
    assert!(matches!(
        old.run_batch(seed).await.unwrap(),
        BatchOutcome::Applied { .. }
    ));
    let history = snapshot(&old).await.unwrap();
    assert_eq!(history.len(), 38);
    let open_rows = || Statement {
        sql: notices::OPEN_ROWS,
        args: vec![],
    };
    let before = old.read(open_rows()).await.unwrap();
    assert_eq!(before.rows.len(), 1);
    old.close().await;

    let upgraded = central(&path, catalog(true, true, true));
    let after = snapshot(&upgraded).await.unwrap();
    assert_eq!(after.len(), 49);
    assert_eq!(
        after[44..]
            .iter()
            .map(|row| row[0].clone())
            .collect::<Vec<_>>(),
        [
            20261230064000_i64,
            20270102010000,
            20270102010001,
            20270102010002,
            20270102010003
        ]
        .map(|version| SqlValue::Integer(version.try_into().unwrap()))
    );
    assert_eq!(&after[..38], history);
    assert_eq!(upgraded.read(open_rows()).await.unwrap(), before);
    assert_eq!(
        upgraded
            .engine_alarm_inputs()
            .await
            .unwrap()
            .earliest_on_grid_due_unix_millis,
        Some(1_200_000)
    );
    upgraded.close().await;
}

#[tokio::test]
async fn fractional_alarm_respects_retry_retirement_and_missing_attempts() {
    use collaboration_central_conformance::open_notice_fixtures as notices;
    use fleet_runtime_ports::CentralStore as _;
    let root = tempfile::tempdir().unwrap();
    let storage = central(
        &root.path().join("fractional.sqlite"),
        catalog(true, true, true),
    );
    let seed = batch(
        &[
            STAMP,
            notices::OPEN_WINDOW,
            notices::OPEN_ITEM,
            notices::DUE_ENTRY,
            notices::WAITING,
        ],
        AlarmUpdate::Unchanged,
    );
    assert!(matches!(
        storage.run_batch(seed).await.unwrap(),
        BatchOutcome::Applied { .. }
    ));
    for (sql, expected) in [
        (notices::FRACTIONAL, Some(1_200_000)),
        (notices::RETRY_BEFORE_FRACTION, Some(900_001)),
        (notices::RETIRE, None),
        (notices::CLEAR, Some(900_001)),
    ] {
        let result = storage
            .run_batch(batch(&[sql], AlarmUpdate::Unchanged))
            .await
            .unwrap();
        assert!(matches!(result, BatchOutcome::Applied { .. }), "{result:?}");
        let actual = storage.engine_alarm_inputs().await.unwrap();
        assert_eq!(actual.earliest_on_grid_due_unix_millis, expected, "{sql}");
        assert_eq!(
            actual,
            central_storage::EngineAlarmTimes {
                earliest_on_grid_due_unix_millis: expected
            }
        );
    }
    storage.close().await;
}

#[tokio::test]
async fn release_254_due_entries_of_every_kind_dispatch_after_the_first_answer() {
    use collaboration_central_conformance::due_drain_scenarios::{
        RELEASE_ATTEMPTS, SEED_RELEASE_DUE,
    };
    use collaboration_central_core::organization_roster::OrganizationRosterRecorder as _;
    let organization: fleet_identity_protocol::OrganizationId =
        serde_json::from_value(serde_json::json!("01890f2e-7b4c-7cc0-98c4-000000000021")).unwrap();
    let root = tempfile::tempdir().unwrap();
    let path = root
        .path()
        .join("central")
        .join(format!("{}.sqlite", organization.as_str()));
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let through_37 = Migrator::with_migrations(
        catalog(true, true, true)
            .iter()
            .filter(|migration| migration.version <= 37)
            .cloned()
            .collect(),
    );
    let old = central(&path, through_37);
    let mut seed = batch(&[STAMP, SEED_RELEASE_DUE], AlarmUpdate::Unchanged);
    seed.statements[1].expect = RowExpectation::Exactly(26);
    assert!(matches!(
        old.run_batch(seed).await.unwrap(),
        BatchOutcome::Applied { .. }
    ));
    let ledger = snapshot(&old).await.unwrap();
    assert_eq!(ledger.len(), 37);
    old.close().await;
    let clock = Arc::new(
        router_clock::GatedClock::starting_at(runtime_primitives::SyncTime::from_unix_millis(
            600_000,
        ))
        .unwrap(),
    );
    // Release 0.1.254 had this organization in its roster; an unknown one is not opened.
    let registry = collaboration_central_tokio::NativeFleetRegistry::open_under_root(
        root.path(),
        HeldClock::at(0),
        Arc::new(fleet_runtime::ClockIds::new(
            crate::storage_support::SharedHeldClock(HeldClock::at(0)),
        )),
    );
    registry
        .record_provisioned_organization(&organization)
        .await
        .unwrap();
    registry.close().await;
    let host = collaboration_central_tokio::TokioWorkspaceHost::open(root.path(), clock)
        .await
        .unwrap();
    let runtime = host.central(&organization).await.unwrap();
    let store = runtime.runtime().statement_host();
    assert_eq!(&snapshot(store).await.unwrap()[..37], ledger);
    assert!(runtime.runtime().due_unit_starts().is_empty());
    collaboration_central_core::fixture_engine_admin(
        runtime.as_ref(),
        collaboration_central_core::EngineAdminControl::Health {},
    )
    .await
    .unwrap();
    let starts = runtime.runtime().due_unit_starts();
    let attempts = store
        .read(Statement {
            sql: RELEASE_ATTEMPTS,
            args: vec![],
        })
        .await
        .unwrap();
    assert_eq!(attempts.rows.len(), fleet_engine::DueKind::GRID.len());
    for kind in fleet_engine::DueKind::GRID {
        assert_eq!(
            starts
                .iter()
                .filter(|unit| unit.machine_kind == kind.tag())
                .count(),
            2,
            "{kind:?}"
        );
        assert!(
            attempts.rows.contains(&vec![
                SqlValue::Text(kind.tag().into()),
                SqlValue::Integer(1.try_into().unwrap()),
                SqlValue::Text("corrupt_row".into())
            ]),
            "{kind:?}"
        );
    }
    host.close().await;
}
