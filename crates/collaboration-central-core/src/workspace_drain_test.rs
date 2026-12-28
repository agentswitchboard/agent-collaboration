use super::*;
use central_engine_test_support::reach::ReachTracker;
use hegel::generators as gs;

#[test]
fn cursor_moves_only_over_the_returned_page() {
    let now = "2030-01-01T00:00:00Z".parse().unwrap();
    let mut reach = ReachTracker::new(&[
        "regression",
        "missing",
        "empty",
        "stalled",
        "overshoot",
        "partial",
        "last",
    ]);
    hegel::Hegel::new(|case: hegel::TestCase| {
        let position = |n: u64| ChangePosition::try_from(n).unwrap();
        let through = position(case.draw(gs::integers::<u64>().max_value(9_007_199_254_740_991)));
        let high = case.draw(gs::sampled_from(vec![
            through,
            ChangePosition::ZERO,
            position(9_007_199_254_740_991),
            position(case.draw(gs::integers::<u64>().max_value(9_007_199_254_740_991))),
        ]));
        let page = case.draw(gs::sampled_from(vec![
            None,
            Some(through),
            Some(high),
            Some(position(case.draw(
                gs::integers::<u64>().max_value(9_007_199_254_740_991),
            ))),
        ]));
        let result = plan_drain_cursor_advance(through, high, page, now);
        if high < through {
            assert_eq!(
                result,
                Err(corrupt("mail_workspace_drains.drained_through_position"))
            );
            reach.mark("regression");
        } else {
            match page {
                Some(last) if (through..high).contains(&last) && last != through => {
                    assert_eq!(result, Ok((last, Some(now))));
                    reach.mark("partial");
                }
                Some(last) if last == high && high > through => {
                    assert_eq!(result, Ok((high, None)));
                    reach.mark("last");
                }
                None if high == through => {
                    assert_eq!(result, Ok((through, None)));
                    reach.mark("empty");
                }
                invalid => {
                    assert_eq!(result, Err(corrupt("workspace_changes.position")));
                    reach.mark(match invalid {
                        None => "missing",
                        Some(last) if last > high => "overshoot",
                        Some(_) => "stalled",
                    });
                }
            }
        }
    })
    .settings(hegel::Settings::new().test_cases(2000).seed(Some(167)))
    .run();
    eprintln!("cursor reach {reach:?}");
    reach.assert_all_reached();
}

#[test]
fn repeated_preset_keeps_the_armed_owner_and_projection() {
    use sqlx::Connection;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let mut db = runtime.block_on(central_engine_test_support::sqlite::database(
        &fleet_storage_schema::workspace_migrations::central_migrator(),
    ));
    let workspace: WorkspaceId = central_engine_test_support::sqlite::key(41)
        .parse()
        .unwrap();
    let start: Timestamp = "2030-01-01T00:00:00Z".parse().unwrap();
    runtime
        .block_on(
            sqlx::query(
                "INSERT INTO directory_workspaces VALUES (?1,'workspace','','active',?2,?2)",
            )
            .bind(workspace.to_string())
            .bind(format_utc_millis(start))
            .execute(&mut db),
        )
        .unwrap();
    let mut reach = ReachTracker::new(&["fresh", "armed", "continuation", "rearm"]);
    hegel::Hegel::new(|case: hegel::TestCase| {
        let delay = case.draw(gs::integers::<i64>().min_value(1).max_value(86_400_000));
        let now = start + chrono::Duration::milliseconds(delay);
        let state = case.draw(gs::sampled_from(vec!["fresh","armed","continuation","rearm"]));
        runtime.block_on(async {
            let mut tx = db.begin().await.unwrap();
            let prior = match state {
                "armed" => Some(start + chrono::Duration::seconds(5)),
                "continuation" => Some(start),
                _ => None,
            };
            if state != "fresh" {
                sqlx::query("INSERT INTO mail_workspace_drains VALUES (?1,7,?2,?3,?3)")
                    .bind(workspace.to_string()).bind(prior.map(format_utc_millis)).bind(format_utc_millis(start))
                    .execute(&mut *tx).await.unwrap();
            }
            if let Some(due) = prior {
                sqlx::query("INSERT INTO engine_due_entries VALUES (?1,'workspace_drain','item',?2,?3,?3,?3,?4,?4)")
                    .bind(central_engine_test_support::sqlite::key(42)).bind(workspace.to_string())
                    .bind(due.timestamp_millis()).bind(format_utc_millis(start))
                    .execute(&mut *tx).await.unwrap();
            }
            let batch = plan_workspace_drain_preset(&workspace, now, None).unwrap();
            assert_eq!(batch.alarm, central_storage::AlarmUpdate::Engine(central_storage::EngineAlarmPlan::Recompute));
            for guarded in batch.statements {
                let mut query = sqlx::query(guarded.statement.sql);
                for value in guarded.statement.args {
                    query = match value {
                        SqlValue::Text(value) => query.bind(value),
                        SqlValue::Integer(value) => query.bind(value.get()),
                        other => panic!("unexpected preset bind {other:?}"),
                    };
                }
                let changed = query.execute(&mut *tx).await.unwrap().rows_affected();
                assert_eq!(changed, u64::from(prior.is_none()));
            }
            let expected = prior.unwrap_or(now + chrono::Duration::seconds(5));
            let found: (String, i64, i64, i64) = sqlx::query_as("SELECT drain_due_at,occurrence_ms,base_due_ms,effective_due_ms FROM mail_workspace_drains JOIN engine_due_entries ON workspace_id=subject_key WHERE work_kind='workspace_drain' AND entry_role='item'")
                .fetch_one(&mut *tx).await.unwrap();
            let ms = expected.timestamp_millis();
            assert_eq!(found,(format_utc_millis(expected),ms,ms,ms));
            tx.rollback().await.unwrap();
        });
        reach.mark(state);
    }).settings(hegel::Settings::new().test_cases(2000).seed(Some(168))).run();
    eprintln!("preset reach {reach:?}");
    reach.assert_all_reached();
}
