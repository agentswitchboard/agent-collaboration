use super::super::support::{Fixture, id};
use fleet_identity_protocol::OrganizationId;
use serde_json::Value;

#[tokio::test]
async fn production_upgrade_reopens_and_an_old_fixture_ledger_is_preserved() {
    let fixture = Fixture::new().await;
    let organization = |number| {
        serde_json::from_value::<OrganizationId>(serde_json::json!(
            id::<workspace_ids::WorkspaceId>(number)
        ))
        .unwrap()
    };
    let upgrade = fixture.host.cold_runtime(&organization(701));
    let fresh = fixture.host.cold_runtime(&organization(702));
    let old_fixture = fixture.host.cold_runtime(&organization(703));
    let endpoint = "raw-engine-due-migration";
    let before = upgrade
        .control::<Result<Value, String>>(endpoint, &"seedMain")
        .await
        .unwrap()
        .unwrap();
    let old_ledger = before["ledger"]["rows"].as_array().unwrap();
    assert_eq!(old_ledger.len(), 4);
    let completed = upgrade
        .control::<Result<Value, String>>(endpoint, &"upgradeDueViews")
        .await
        .unwrap()
        .unwrap();
    let fresh_snapshot = fresh
        .control::<Result<Value, String>>(endpoint, &"seedDueViews")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        &completed["ledger"]["rows"].as_array().unwrap()[..4],
        old_ledger
    );
    assert_eq!(completed, fresh_snapshot);
    assert_eq!(completed["alarm"], serde_json::json!([300_000, null]));
    let _ = upgrade.control::<Value>(endpoint, &"reset").await;
    assert_eq!(
        upgrade
            .control::<Result<Value, String>>(endpoint, &"inspect")
            .await
            .unwrap()
            .unwrap(),
        completed,
    );
    let saved = old_fixture
        .control::<Result<Value, String>>(endpoint, &"seedOldFixture")
        .await
        .unwrap()
        .unwrap();
    let failure = old_fixture
        .control::<Result<Value, String>>(endpoint, &"upgradeDueViews")
        .await
        .unwrap()
        .unwrap_err();
    assert!(
        failure.contains("migration 5") && failure.contains("modified"),
        "{failure}"
    );
    assert_eq!(
        old_fixture
            .control::<Result<Value, String>>(endpoint, &"inspect")
            .await
            .unwrap()
            .unwrap(),
        saved,
    );
    fixture.host.close().await;
}

#[tokio::test]
async fn fresh_production_catalog_contains_machine_allowances_and_an_empty_due_table() {
    let fixture = Fixture::new().await;
    let org = serde_json::from_value::<OrganizationId>(serde_json::json!(id::<
        workspace_ids::WorkspaceId,
    >(704)))
    .unwrap();
    let current = fixture.host.cold_runtime(&org);
    let catalog = current
        .control::<Result<Value, String>>("raw-engine-due-migration", &"seedCurrent")
        .await
        .unwrap()
        .unwrap();
    let ledger = catalog["ledger"]["rows"].as_array().unwrap();
    let migrations = fleet_storage_schema::workspace_migrations::central_migrator();
    assert_eq!(ledger.len(), 49);
    let full_history = serde_json::from_value(catalog["production_history"].clone()).unwrap();
    collaboration_central_conformance::workspace_schema_fixture::check_applied_migrations(
        &full_history,
        migrations
            .iter()
            .filter(|migration| migration.description != "engine probe fixture")
            .map(|migration| {
                (
                    migration.version,
                    migration.description.as_ref(),
                    migration.checksum.as_ref(),
                )
            }),
    )
    .unwrap();
    let tables = current.read(central_storage::Statement {
        sql: "SELECT COUNT(*) AS allowances, (SELECT COUNT(*) FROM engine_due_entries) AS due_entries FROM login_machine_allowances",
        args: vec![],
    }).await.unwrap();
    let zero = central_storage::SqlValue::Integer(0.try_into().unwrap());
    assert_eq!(tables.rows, [[zero.clone(), zero]]);
    assert_eq!(catalog["alarm"], serde_json::json!([null, null]));
    fixture.host.close().await;
}

#[tokio::test]
async fn open_notice_upgrade_preserves_the_window_and_its_retry() {
    let fixture = Fixture::new().await;
    let org: OrganizationId =
        serde_json::from_value(serde_json::json!(id::<workspace_ids::WorkspaceId>(705))).unwrap();
    let store = fixture.host.cold_runtime(&org);
    let snapshot = async |operation: &str| {
        store
            .control::<Result<Value, String>>("raw-engine-due-migration", &operation)
            .await
            .unwrap()
            .unwrap()
    };
    let before = snapshot("seedBeforeOpenNoticeIndexes").await;
    let history = before["ledger"]["rows"].as_array().unwrap();
    assert_eq!(history.len(), 38);
    assert_eq!(before["open_notices"]["rows"].as_array().unwrap().len(), 1);
    assert_eq!(before["alarm"], serde_json::json!([1_200_000, null]));

    let after = snapshot("upgradeOpenNoticeIndexes").await;
    let upgraded = after["ledger"]["rows"].as_array().unwrap();
    assert_eq!(upgraded.len(), 49);
    assert_eq!(&upgraded[..38], history);
    assert_eq!(after["open_notices"], before["open_notices"]);
    assert_eq!(after["alarm"], before["alarm"]);
    fixture.host.close().await;
}

#[tokio::test]
async fn fractional_alarm_reads_stay_bounded_as_unrelated_attempts_grow() {
    use super::super::engine_v2_support::{integer, raw, rows, runtime};
    use collaboration_central_conformance::open_notice_fixtures as notices;
    let mut measured = Vec::new();
    for count in [100, 5000] {
        let fixture = Fixture::new().await;
        let store = runtime(&fixture).await;
        for sql in [
            notices::OPEN_WINDOW,
            notices::OPEN_ITEM,
            notices::DUE_ENTRY,
            notices::WAITING,
            notices::FRACTIONAL,
        ] {
            raw(&store, sql, vec![]).await;
        }
        raw(&store, notices::UNRELATED_FAILURES, vec![integer(count)]).await;
        assert_eq!(
            rows(
                &store,
                "SELECT count(*) FROM engine_work_attempts WHERE machine_kind='notice_window'",
                vec![]
            )
            .await,
            [[integer(count + 1)]]
        );
        let read = async || {
            let (alarm, reads): (Option<i64>, Vec<u64>) =
                store.control("indexed-alarm-reads", &()).await.unwrap();
            let [cost] = reads.as_slice() else {
                panic!("expected one indexed alarm read: {reads:?}")
            };
            (alarm, *cost)
        };
        let (alarm, cost) = read().await;
        assert_eq!(alarm, Some(1_200_000));
        eprintln!("workerd alarm attempts={count} rowsRead={cost}");
        measured.push(cost);
        for (sql, expected) in [
            (notices::RETRY_BEFORE_FRACTION, Some(900_001)),
            (notices::RETIRE, None),
            (notices::CLEAR, Some(900_001)),
        ] {
            raw(&store, sql, vec![]).await;
            assert_eq!(read().await.0, expected);
        }
        fixture.host.close().await;
    }
    assert!(
        measured[0] > 0 && measured[1] > 0 && measured[1] < 2 * measured[0],
        "{measured:?}"
    );
}

#[tokio::test]
async fn release_254_due_entries_of_every_kind_dispatch_after_the_first_answer() {
    use collaboration_central_conformance::due_drain_scenarios::RELEASE_ATTEMPTS;
    let organization: fleet_identity_protocol::OrganizationId =
        serde_json::from_value(serde_json::json!("01890f2e-7b4c-7cc0-98c4-000000000021")).unwrap();
    use central_storage::{SqlValue, Statement};
    let f = Fixture::new().await;
    let store = f.host.cold_runtime(&organization);
    let endpoint = "raw-engine-due-migration";
    let seed = store
        .control::<Result<Value, String>>(endpoint, &"seedReleaseDue")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(seed["ledger"]["rows"].as_array().unwrap().len(), 37);
    let _ = store.control::<Value>(endpoint, &"reset").await;
    let store = f.host.central(&organization).await;
    assert!(store.due_unit_starts().await.is_empty());
    let _: Value = store
        .control(
            "engine-admin-control",
            &collaboration_central_core::EngineAdminControl::Health {},
        )
        .await
        .unwrap();
    let starts = store.due_unit_starts().await;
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
    f.host.close().await;
}
