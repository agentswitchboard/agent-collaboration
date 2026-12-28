use super::*;
fn drain_state(f: &Fixture) -> Statement {
    Statement {
        sql: "SELECT drained_through_position, drain_due_at FROM mail_workspace_drains WHERE workspace_id=?",
        args: vec![text(&f.workspace)],
    }
}

fn stored_position(value: &SqlValue) -> u64 {
    let SqlValue::Integer(position) = value else {
        panic!("expected position, got {value:?}")
    };
    position.get().try_into().unwrap()
}

#[tokio::test]
async fn post_drain_skips_queued_notice_scan_and_ignores_unrelated_corrupt_notice() {
    let f = Fixture::new().await;
    let area = f.area(8500).await;
    let thread = f.thread(8501, area).await;
    let (_, recipient) = joined_observer(&f, &thread).await;
    created(f.call(8502, post(&thread, vec![])).await);
    let runtime = f.host.central(f.caller.organization_id()).await.unwrap();
    let store = runtime.runtime().statement_host();
    f.advance(Duration::from_secs(900)).await;
    runtime.after_event().await.unwrap();
    corruption::execute(&f, "UPDATE mail_messages SET body='not-json' WHERE recipient_actor=? AND state='queued' AND message_kind='notice'", vec![text(&recipient)]).await;
    let damaged = || Statement {
        sql: "SELECT body FROM mail_messages WHERE recipient_actor=? AND state='queued' AND message_kind='notice'",
        args: vec![text(&recipient)],
    };
    assert_eq!(
        store.read(damaged()).await.unwrap().rows,
        [[text("not-json")]]
    );
    let before = store.read(drain_state(&f)).await.unwrap();
    let reply = f.call(8503, post(&thread, vec![])).await;
    let m::WorkspaceResult::Done(m::WorkspaceAnswer::Created { position, .. }) = reply.result
    else {
        panic!("post refused")
    };
    assert!(position.get() > stored_position(&before.rows[0][0]));
    let after = store.read(drain_state(&f)).await.unwrap();
    assert_eq!(stored_position(&after.rows[0][0]), position.get());
    assert_eq!(after.rows[0][1], SqlValue::Null);
    assert_eq!(
        runtime.drain_workspace(&f.workspace).await.unwrap().through,
        position
    );
    assert_eq!(
        store.read(damaged()).await.unwrap().rows,
        [[text("not-json")]]
    );
    f.host.close().await;
}

#[tokio::test]
async fn large_workspace_backlog_drains_in_bounded_pages_without_skipping_changes() {
    let f = Fixture::new().await;
    f.area(8510).await;
    let runtime = f.host.central(f.caller.organization_id()).await.unwrap();
    let store = runtime.runtime().statement_host();
    let _alarm_driver = runtime
        .runtime()
        .pause_points()
        .hold_engine(PausePoint::BeforeDriveGuard, "driver");
    let drains = runtime.runtime().legacy_unit_invocations().drains;
    let base_pos = seed_drain_backlog(&f, 260).await;
    for (offset, pending) in [(250, true), (260, false)] {
        let page = runtime.drain_workspace(&f.workspace).await.unwrap();
        assert_eq!(page.through.get(), base_pos + offset);
        let cursor = store.read(drain_state(&f)).await.unwrap();
        assert_eq!(stored_position(&cursor.rows[0][0]), base_pos + offset);
        if pending {
            assert!(matches!(&cursor.rows[0][1], SqlValue::Text(_)));
        } else {
            assert_eq!(cursor.rows[0][1], SqlValue::Null);
        }
        assert_eq!(runtime.runtime().legacy_unit_invocations().drains, drains);
    }
    drop(_alarm_driver);
    f.host.close().await;
}

async fn seed_drain_backlog(f: &Fixture, changes: u32) -> u64 {
    let runtime = super::super::super::engine_v2_support::runtime(f).await;
    let store = runtime.runtime().statement_host();
    let base = runtime
        .runtime()
        .inspect_workspace(
            &f.workspace,
            Statement {
                sql: "SELECT COALESCE(MAX(position), 0) FROM workspace_changes",
                args: vec![],
            },
        )
        .await
        .unwrap();
    let base_pos = stored_position(&base.rows[0][0]);
    assert_eq!(
        store.read(drain_state(f)).await.unwrap().rows,
        [[base.rows[0][0].clone(), SqlValue::Null]]
    );
    f.workspace_execute(
        "WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM seq WHERE n < ?2)
         INSERT INTO workspace_changes(change_id,position,item_kind,item_id,change_kind,actor,created_at,updated_at)
         SELECT printf('019f0000-0000-7000-8000-%012x', n), ?1+n, 'area',
                printf('019f0000-0000-7000-8001-%012x', n), 'created', actor, created_at, updated_at
         FROM seq CROSS JOIN workspace_changes WHERE position=?1",
        vec![
            base.rows[0][0].clone(),
            SqlValue::Integer(i64::from(changes).try_into().unwrap()),
        ],
        central_storage::RowExpectation::Exactly(u64::from(changes)),
    ).await;

    base_pos
}

/// Time passes inside every batch, so the rest of a page is stored later than its batch began.
#[tokio::test]
async fn a_backlog_on_a_running_clock_stops_after_four_pages_and_waits_for_the_alarm() {
    use super::super::super::engine_v2_support::{
        alarm_ms, next_mark, runtime, seed_workspace_drain,
    };
    let f = Fixture::new().await;
    f.area(8530).await;
    let runtime = runtime(&f).await;
    let points = runtime.runtime().pause_points();
    let _park = points.hold_engine(PausePoint::BeforeDriveGuard, "driver");
    let base = seed_drain_backlog(&f, 1_100).await;
    let due = f.clock.utc_now();
    seed_workspace_drain(&runtime, &f.workspace, due).await;
    let drains = runtime.runtime().legacy_unit_invocations().drains;
    let batches: Vec<_> = (0..4)
        .map(|_| points.hold_engine(PausePoint::AfterEngineLoad, f.workspace.as_str()))
        .collect();

    let event = tokio::spawn({
        let runtime = runtime.clone();
        async move { runtime.after_event().await }
    });
    for (number, mut batch) in (1..).zip(batches) {
        batch.until_held().await;
        f.set_utc_while_a_batch_is_held(due + chrono::Duration::milliseconds(5 * number));
        batch.release();
    }
    event.await.unwrap().unwrap();

    let cursor = runtime
        .runtime()
        .statement_host()
        .read(drain_state(&f))
        .await
        .unwrap();
    assert_eq!(stored_position(&cursor.rows[0][0]), base + 1_000);
    assert_eq!(
        runtime.runtime().legacy_unit_invocations().drains,
        drains + 4
    );
    assert_eq!(
        alarm_ms(&runtime),
        Some(next_mark(due).timestamp_millis()),
        "the rest waits for the next event or the alarm"
    );
    f.host.close().await;
}

#[tokio::test]
async fn another_write_preserves_the_page_continuation_until_its_drain() {
    use super::super::super::engine_v2_support::{
        assert_drain_parity, integer, rows, runtime, stamp,
    };
    let f = Fixture::new().await;
    f.area(8520).await;
    let runtime = runtime(&f).await;
    let _park = runtime
        .runtime()
        .pause_points()
        .hold_engine(PausePoint::BeforeDriveGuard, "driver");
    let base = seed_drain_backlog(&f, 260).await;
    let now = f.clock.utc_now();
    let first = runtime.drain_workspace(&f.workspace).await.unwrap();
    assert_eq!(first.through.get(), base + 250);
    assert_drain_parity(&f).await;
    let mut held = runtime
        .runtime()
        .pause_points()
        .hold(&f.workspace, PausePoint::AfterStoreApplied);
    let observed = async {
        held.until_held().await;
        let times = rows(&runtime,
            "SELECT drain_due_at,base_due_ms,effective_due_ms FROM mail_workspace_drains JOIN engine_due_entries ON subject_key=workspace_id WHERE work_kind='workspace_drain' AND entry_role='item' AND workspace_id=?",
            vec![text(&f.workspace)]).await;
        assert_eq!(
            times,
            [[
                stamp(now),
                integer(now.timestamp_millis()),
                integer(now.timestamp_millis())
            ]]
        );
        held.release();
    };
    tokio::join!(f.area(8521), observed);
    let cursor = runtime
        .runtime()
        .statement_host()
        .read(drain_state(&f))
        .await
        .unwrap();
    assert_eq!(stored_position(&cursor.rows[0][0]), base + 261);
    assert_eq!(cursor.rows[0][1], SqlValue::Null);
    assert_drain_parity(&f).await;
    f.host.close().await;
}
