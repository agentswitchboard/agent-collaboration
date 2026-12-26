//! Deadlines crossed during a reply's claim, on the organization's injected clock.
use super::*;
use crate::workspace_requests::engine_v2_support::seed_workspace_drain;
use workspace_model as m;

async fn start_reply(fixture: &Fixture, runtime: &Runtime) -> tokio::task::JoinHandle<()> {
    let traffic = probe_id(36701);
    seed_probe(runtime, traffic, traffic, None, "reply").await;
    let caller = if fixture.clock.utc_now().timestamp()
        >= fixture.caller.connection().effective_expires_at().0
    {
        fixture.fresh_caller(&fixture.caller).await
    } else {
        fixture.caller.clone()
    };
    let runtime = runtime.clone();
    tokio::spawn(async move {
        let answer = runtime
            .request_probe(&caller, probe_request(36702, traffic, ProbeEvent::Run))
            .await
            .unwrap();
        assert!(matches!(
            answer,
            collaboration_central_core::engine_probe::EngineRequestOutcome::Answer { .. }
        ));
    })
}

/// The notice windows that ran, each with its batch's start, sorted.
fn notice_window_runs(runtime: &Runtime) -> Vec<(String, i64)> {
    let mut runs: Vec<_> = runtime
        .runtime()
        .due_unit_starts()
        .into_iter()
        .filter(|unit| unit.machine_kind == "notice_window")
        .map(|unit| (unit.subject_key, unit.batch_start_unix_millis))
        .collect();
    runs.sort();
    runs
}

/// How many notice windows are open.
async fn open_windows(runtime: &Runtime) -> i64 {
    count(
        runtime,
        "SELECT COUNT(*) FROM mail_notification_windows",
        vec![],
    )
    .await
}

#[tokio::test]
async fn a_window_crossing_the_last_pass_runs_without_an_alarm_or_another_clock_step() {
    let fixture = Fixture::new().await;
    let runtime = runtime(&fixture).await;
    open_notice_window(&fixture, 36710).await;
    let _driver = runtime
        .runtime()
        .pause_points()
        .hold_engine(PausePoint::BeforeDriveGuard, "driver");
    // Straddle the real cadence boundary. An arbitrary millisecond
    // deadline in the window itself would be rejected as corrupt.
    let due = at(fixture.clock.utc_now(), 15, 0, 0);
    assert_eq!(window_due(&runtime).await, vec![vec![stamp(due)]]);
    let windows = open_windows(&runtime).await;
    assert!(windows > 0);
    let start = due - chrono::Duration::milliseconds(200);
    fixture.set_utc(start).await;
    seed_workspace_drain(&runtime, &fixture.workspace, start).await;
    let before = runtime.runtime().alarm_completion_count();
    let mut pass = runtime
        .runtime()
        .pause_points()
        .hold_engine(PausePoint::BeforeDueContinuation, "1");
    let reply = start_reply(&fixture, &runtime).await;
    pass.until_held().await;
    assert_eq!(notices(&runtime).await, 0);
    let end = at(start, 0, 0, 400);
    fixture.set_utc_while_a_batch_is_held(end);
    pass.release();
    reply.await.unwrap();

    assert_eq!(notices(&runtime).await, windows);
    assert_eq!(runtime.runtime().alarm_completion_count(), before);
    assert_eq!(fixture.clock.utc_now(), end);
    let runs = notice_window_runs(&runtime);
    assert_eq!(i64::try_from(runs.len()).unwrap(), windows, "{runs:?}");
    let subjects: std::collections::BTreeSet<_> = runs.iter().map(|(subject, _)| subject).collect();
    assert_eq!(subjects.len(), runs.len(), "no window runs twice: {runs:?}");
    assert!(
        runs.iter().all(|(_, at)| *at == end.timestamp_millis()),
        "{runs:?}"
    );
    fixture.host.close().await;
}

#[tokio::test]
async fn closing_a_pass_does_not_retry_its_failed_window() {
    let fixture = Fixture::new().await;
    let runtime = runtime(&fixture).await;
    open_notice_window(&fixture, 36720).await;
    let _driver = runtime
        .runtime()
        .pause_points()
        .hold_engine(PausePoint::BeforeDriveGuard, "driver");
    let start = at(fixture.clock.utc_now(), 15, 0, 0);
    assert_eq!(window_due(&runtime).await, vec![vec![stamp(start)]]);
    // The poster and the observer each have a window, both due at `start`.
    let windows = open_windows(&runtime).await;
    assert!(windows > 0);
    fixture.set_utc(start).await;
    raw(
        &runtime,
        "DELETE FROM mail_notification_window_items",
        vec![],
    )
    .await;
    let mut pass = runtime
        .runtime()
        .pause_points()
        .hold_engine(PausePoint::BeforeDueContinuation, "1");
    let reply = start_reply(&fixture, &runtime).await;
    pass.until_held().await;
    let end = at(start, 0, 0, 400);
    fixture.set_utc_while_a_batch_is_held(end);
    pass.release();
    reply.await.unwrap();

    let runs = notice_window_runs(&runtime);
    assert_eq!(i64::try_from(runs.len()).unwrap(), windows, "{runs:?}");
    let subjects: std::collections::BTreeSet<_> = runs.iter().map(|(subject, _)| subject).collect();
    assert_eq!(subjects.len(), runs.len(), "no window runs twice: {runs:?}");
    assert!(
        runs.iter().all(|(_, at)| *at == start.timestamp_millis()),
        "{runs:?}"
    );
    let failures = count(
        &runtime,
        "SELECT COUNT(*) FROM engine_work_attempts WHERE machine_kind='notice_window' AND state='failing'",
        vec![],
    ).await;
    assert_eq!(failures, windows);
    assert_eq!(notices(&runtime).await, 0);
    assert_eq!(
        alarm_ms(&runtime),
        ms(central_engine_model::next_five_minute_mark(start).unwrap())
    );
    fixture.host.close().await;
}

async fn create_workspace(fixture: &Fixture, request: u32) -> m::WorkspaceId {
    let created = call(
        &fixture.host,
        &fixture.caller,
        None,
        request,
        m::WorkspaceOperation::CreateWorkspace {
            name: name(&format!("Drain {request}")),
        },
    )
    .await;
    let m::WorkspaceResult::Done(m::WorkspaceAnswer::WorkspaceCreated { workspace }) =
        created.result
    else {
        panic!("expected a workspace")
    };
    workspace.workspace_id
}

#[tokio::test]
async fn successive_deadlines_transfer_once_each_then_stop() {
    let fixture = Fixture::new().await;
    let runtime = runtime(&fixture).await;
    let workspaces = [
        fixture.workspace.clone(),
        create_workspace(&fixture, 36731).await,
        create_workspace(&fixture, 36732).await,
        create_workspace(&fixture, 36733).await,
    ];
    let _driver = runtime
        .runtime()
        .pause_points()
        .hold_engine(PausePoint::BeforeDriveGuard, "driver");
    let start = fixture.clock.utc_now();
    let before = runtime.runtime().alarm_completion_count();
    let offset = runtime.runtime().due_unit_starts().len();
    let mut deadlines = Vec::new();
    for (step, workspace) in (0..).zip(&workspaces) {
        let due = at(start, 0, 0, step * 200);
        seed_workspace_drain(&runtime, workspace, due).await;
        deadlines.push((workspace.to_string(), due.timestamp_millis()));
    }
    let mut holds = Vec::new();
    for _ in 1..workspaces.len() {
        let pass = runtime
            .runtime()
            .pause_points()
            .hold_engine(PausePoint::BeforeDueContinuation, "1");
        holds.push(pass);
    }
    let reply = start_reply(&fixture, &runtime).await;
    for (step, mut pass) in (1..).zip(holds) {
        pass.until_held().await;
        let next = at(start, 0, 0, step * 200);
        fixture.set_utc_while_a_batch_is_held(next);
        pass.release();
    }
    reply.await.unwrap();
    let starts: Vec<_> = runtime
        .runtime()
        .due_unit_starts()
        .into_iter()
        .skip(offset)
        .filter(|unit| unit.machine_kind == "workspace_drain")
        .map(|unit| (unit.subject_key, unit.batch_start_unix_millis))
        .collect();
    assert_eq!(starts, deadlines);
    assert_eq!(runtime.runtime().alarm_completion_count(), before);
    assert_eq!(
        count(
            &runtime,
            "SELECT COUNT(*) FROM mail_workspace_drains WHERE drain_due_at IS NOT NULL",
            vec![]
        )
        .await,
        0
    );
    fixture.host.close().await;
}

#[tokio::test]
async fn windows_and_drains_due_together_run_once_in_one_pass() {
    let fixture = Fixture::new().await;
    let runtime = runtime(&fixture).await;
    open_notice_window(&fixture, 36750).await;
    let workspaces = [
        fixture.workspace.clone(),
        create_workspace(&fixture, 36761).await,
        create_workspace(&fixture, 36762).await,
        create_workspace(&fixture, 36763).await,
    ];
    let _driver = runtime
        .runtime()
        .pause_points()
        .hold_engine(PausePoint::BeforeDriveGuard, "driver");
    let start = at(fixture.clock.utc_now(), 15, 0, 0);
    assert_eq!(window_due(&runtime).await, vec![vec![stamp(start)]]);
    let windows = open_windows(&runtime).await;
    assert!(windows > 0);
    for workspace in &workspaces {
        seed_workspace_drain(&runtime, workspace, start).await;
    }
    let offset = runtime.runtime().due_unit_starts().len();
    fixture.set_utc(start).await;
    let reply = start_reply(&fixture, &runtime).await;
    reply.await.unwrap();

    // Every unit takes Central's turn; none is set aside because a sibling holds it.
    let units: Vec<_> = runtime
        .runtime()
        .due_unit_starts()
        .into_iter()
        .skip(offset)
        .map(|unit| (unit.machine_kind, unit.subject_key))
        .filter(|(kind, _)| kind == "notice_window" || kind == "workspace_drain")
        .collect();
    let distinct: std::collections::BTreeSet<_> = units.iter().collect();
    assert_eq!(distinct.len(), units.len(), "no unit runs twice: {units:?}");
    let drained: std::collections::BTreeSet<_> = units
        .iter()
        .filter(|(kind, _)| kind == "workspace_drain")
        .map(|(_, workspace)| workspace.clone())
        .collect();
    let expected: std::collections::BTreeSet<_> =
        workspaces.iter().map(ToString::to_string).collect();
    assert_eq!(drained, expected);
    assert_eq!(
        i64::try_from(units.len() - drained.len()).unwrap(),
        windows,
        "{units:?}"
    );
    assert_eq!(
        count(
            &runtime,
            "SELECT COUNT(*) FROM mail_workspace_drains WHERE drain_due_at IS NOT NULL",
            vec![]
        )
        .await,
        0
    );
    assert_eq!(
        notices(&runtime).await,
        windows,
        "one notice for each window"
    );
    fixture.host.close().await;
}

#[tokio::test]
async fn an_alarm_wakes_a_claim_waiting_on_another_workspace() {
    let fixture = Fixture::new().await;
    let runtime = runtime(&fixture).await;
    let other = create_workspace(&fixture, 36741).await;
    let _driver = runtime
        .runtime()
        .pause_points()
        .hold_engine(PausePoint::BeforeDriveGuard, "driver");
    let start = fixture.clock.utc_now();
    let due = at(start, 0, 6, 0);
    seed_workspace_drain(&runtime, &other, due).await;
    let mut writer = runtime
        .runtime()
        .pause_points()
        .hold(&fixture.workspace, PausePoint::AfterStoreApplied);
    let pending = tokio::spawn({
        let runtime = runtime.clone();
        let caller = fixture.caller.clone();
        let workspace = fixture.workspace.clone();
        async move {
            runtime
                .request(
                    &caller,
                    m::WorkspaceRequest {
                        request_id: Some(id(36742)),
                        workspace_id: Some(workspace),
                        operation: m::WorkspaceOperation::CreateArea {
                            name: name("Held write"),
                            description: "Test description".to_owned().try_into().unwrap(),
                        },
                    },
                )
                .await
                .unwrap()
        }
    });
    writer.until_held().await;
    let busy = at(start, 0, 5, 0);
    fixture.set_utc_while_a_batch_is_held(busy);
    let mut waiting = runtime
        .runtime()
        .pause_points()
        .hold_engine(PausePoint::BeforeDueContinuation, "waiting_for_turn");
    let mut second = runtime
        .runtime()
        .pause_points()
        .hold_engine(PausePoint::BeforeDueContinuation, "2");
    let reply = start_reply(&fixture, &runtime).await;
    waiting.until_held().await;
    let outstanding = |workspace: &m::WorkspaceId| {
        count(
            &runtime,
            "SELECT COUNT(*) FROM mail_workspace_drains WHERE workspace_id=? AND drain_due_at IS NOT NULL",
            vec![text(workspace)],
        )
    };
    assert_eq!(outstanding(&other).await, 1);
    waiting.release();
    fixture.set_utc_while_a_batch_is_held(due);
    runtime.after_event().await.unwrap();
    second.until_held().await;
    assert_eq!(outstanding(&other).await, 0);
    assert_eq!(outstanding(&fixture.workspace).await, 1);
    assert!(!pending.is_finished());
    second.release();
    writer.release();
    assert!(matches!(
        pending.await.unwrap().result,
        m::WorkspaceResult::Done(_)
    ));
    reply.await.unwrap();
    assert_eq!(outstanding(&fixture.workspace).await, 0);
    fixture.host.close().await;
}
