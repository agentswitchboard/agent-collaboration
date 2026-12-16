use super::super::support::Fixture;
use super::engine_probe_support::{integer, runtime};
use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, RowExpectation, SqlValue, Statement,
    StatementBatch,
};
use collaboration_central_conformance::alarm_input_scenarios::{
    ALARM_INPUT_SCENARIOS, CORRUPT_ALARM_INPUT_SCENARIOS,
};
use fleet_runtime_ports::CentralStore as _;

#[tokio::test]
async fn frozen_view_keeps_its_contract_and_projected_reads_detect_no_raw_grid_writes() {
    let fixture = Fixture::new().await;
    let runtime = runtime(&fixture).await;
    let store = runtime.runtime().statement_host();
    for scenario in CORRUPT_ALARM_INPUT_SCENARIOS
        .iter()
        .chain(ALARM_INPUT_SCENARIOS)
    {
        if !scenario.writes.is_empty() {
            let statements = scenario
                .writes
                .iter()
                .map(|&(sql, count)| GuardedStatement {
                    statement: Statement { sql, args: vec![] },
                    expect: RowExpectation::Exactly(count),
                })
                .collect();
            let batch = store
                .run_batch(StatementBatch {
                    statements,
                    alarm: AlarmUpdate::Unchanged,
                })
                .await
                .unwrap();
            assert!(
                matches!(batch, BatchOutcome::Applied { .. }),
                "{}: {batch:?}",
                scenario.name
            );
        }
        if scenario
            .name
            .starts_with("active schedule with null due date")
        {
            let effective_due_ms = scenario.expected[0].unwrap();
            let key = SqlValue::Text("01890f2e-7b4c-7cc0-98c4-000000000014".into());
            let oracle = include_str!(
                "../../../../../collaboration-central-core/tests/fixtures/main-schedules.sql"
            );
            for (horizon_ms, expected) in [
                (effective_due_ms - 1, vec![]),
                (
                    effective_due_ms,
                    vec![vec![key, integer(0), integer(effective_due_ms)]],
                ),
            ] {
                let previous = store
                    .read(Statement {
                        sql: oracle,
                        args: vec![integer(horizon_ms), integer(250)],
                    })
                    .await
                    .unwrap();
                assert_eq!(previous.rows, expected, "main list: {}", scenario.name);
                let horizon =
                    fleet_runtime_ports::EngineTime::from_timestamp_millis(horizon_ms).unwrap();
                let typed = fleet_engine::read_due_rows(
                    store,
                    fleet_runtime_ports::DueListKind::Schedules,
                    horizon,
                    250,
                )
                .await
                .unwrap_or_else(|_| panic!("typed schedule list failed"));
                assert!(
                    typed.is_empty(),
                    "unprojected schedule must stay out of dispatch: {}",
                    scenario.name
                );
            }
        }
        let main = store
            .read(Statement {
                sql: collaboration_central_core::ENGINE_ALARM_INPUTS,
                args: vec![],
            })
            .await
            .unwrap();
        let expected_cells = scenario
            .expected
            .map(|value| value.map_or(SqlValue::Null, integer));
        assert_eq!(
            main.rows,
            vec![expected_cells.to_vec()],
            "main: {}",
            scenario.name
        );
        let actual = {
            let times = store.engine_alarm_inputs().await.unwrap();
            [
                times.earliest_on_grid_due_unix_millis,
                times.earliest_legacy_due_unix_millis,
            ]
        };
        assert_eq!(
            actual, scenario.expected_without_projection,
            "checked projection: {}",
            scenario.name
        );
    }
    fixture.host.close().await;
}

#[tokio::test]
async fn lone_damaged_workspace_drain_drives_indexed_alarm() {
    let fixture = Fixture::new().await;
    let runtime = runtime(&fixture).await;
    let store = runtime.runtime().statement_host();
    let read_alarm = async || {
        let times = store.engine_alarm_inputs().await.unwrap();
        [
            times.earliest_on_grid_due_unix_millis,
            times.earliest_legacy_due_unix_millis,
        ]
    };
    let apply = async |sql: &[&'static str]| {
        let statements = sql
            .iter()
            .map(|&sql| GuardedStatement {
                statement: Statement { sql, args: vec![] },
                expect: RowExpectation::Exactly(1),
            })
            .collect();
        let batch = store
            .run_batch(StatementBatch {
                statements,
                alarm: AlarmUpdate::Unchanged,
            })
            .await
            .unwrap();
        assert!(matches!(batch, BatchOutcome::Applied { .. }), "{batch:?}");
    };

    assert_eq!(read_alarm().await, [None, None]);
    apply(&[
        "INSERT INTO engine_due_entries (due_entry_id,work_kind,entry_role,subject_key,occurrence_ms,base_due_ms,effective_due_ms,created_at,updated_at)
         VALUES ('019f0000-0000-7000-8000-000000000041','workspace_drain','item','ws-above',9223372036855,9223372036855,9223372036855,'1970-01-01T00:00:00.000Z','1970-01-01T00:00:00.000Z')",
        "INSERT INTO engine_work_attempts (attempt_id,machine_kind,subject_key,state,failure_count,next_try_at,last_failure,last_failure_detail,first_failed_at,last_failed_at,created_at,updated_at)
         VALUES ('019f0000-0000-7000-8000-000000000042','workspace_drain','ws-above','failing',1,'1970-01-01T00:07:00.000Z','corrupt_row','effective_due_ms','1970-01-01T00:00:00.000Z','1970-01-01T00:00:00.000Z','1970-01-01T00:00:00.000Z','1970-01-01T00:00:00.000Z')",
    ]).await;
    assert_eq!(read_alarm().await, [Some(420_000), None]);
    apply(&["DELETE FROM engine_work_attempts WHERE machine_kind='workspace_drain' AND subject_key='ws-above'"]).await;
    assert_eq!(read_alarm().await, [Some(0), None]);
    apply(&["DELETE FROM engine_due_entries WHERE work_kind='workspace_drain' AND subject_key='ws-above'"]).await;
    assert_eq!(read_alarm().await, [None, None]);

    apply(&["INSERT INTO engine_due_entries (due_entry_id,work_kind,entry_role,subject_key,occurrence_ms,base_due_ms,effective_due_ms,created_at,updated_at)
             VALUES ('019f0000-0000-7000-8000-000000000043','workspace_drain','item','ws-below',120000,120000,-9223372036855,'1970-01-01T00:00:00.000Z','1970-01-01T00:00:00.000Z')"]).await;
    assert_eq!(read_alarm().await, [Some(0), None]);
    apply(&["DELETE FROM engine_due_entries WHERE work_kind='workspace_drain' AND subject_key='ws-below'"]).await;
    assert_eq!(read_alarm().await, [None, None]);

    apply(&["INSERT INTO engine_due_entries (due_entry_id,work_kind,entry_role,subject_key,occurrence_ms,base_due_ms,effective_due_ms,created_at,updated_at)
             VALUES ('019f0000-0000-7000-8000-000000000044','workspace_drain','item','ws-frac',240000,240000,240000.25,'1970-01-01T00:00:00.000Z','1970-01-01T00:00:00.000Z')"]).await;
    assert_eq!(read_alarm().await, [Some(240_001), None]);
    apply(&["DELETE FROM engine_due_entries WHERE work_kind='workspace_drain' AND subject_key='ws-frac'"]).await;
    assert_eq!(read_alarm().await, [None, None]);

    // SQLite's TEXT affinity would store an uncast 42 as a readable subject.
    apply(&["INSERT INTO engine_due_entries (due_entry_id,work_kind,entry_role,subject_key,occurrence_ms,base_due_ms,effective_due_ms,created_at,updated_at)
             VALUES ('019f0000-0000-7000-8000-000000000045','workspace_drain','item',CAST(42 AS BLOB),120000,120000,120000,'1970-01-01T00:00:00.000Z','1970-01-01T00:00:00.000Z')"]).await;
    let storage = store
        .read(Statement {
            sql: "SELECT typeof(subject_key) FROM engine_due_entries WHERE work_kind = 'workspace_drain'",
            args: vec![],
        })
        .await
        .unwrap();
    assert_eq!(storage.rows, [[SqlValue::Text("blob".into())]]);
    assert_eq!(read_alarm().await, [None, None]);
    fixture.host.close().await;
}
