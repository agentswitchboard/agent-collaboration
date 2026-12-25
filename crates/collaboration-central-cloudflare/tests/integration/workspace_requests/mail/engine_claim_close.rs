//! Deadlines crossed during a reply's claim, on the organization's injected clock.
use super::*;
use crate::workspace_requests::engine_v2_support::seed_workspace_drain;
use workspace_model as m;

async fn start_reply(fixture: &Fixture, runtime: &Runtime) -> tokio::task::JoinHandle<()> {
    let traffic = probe_id(36701);
    seed_probe(runtime, traffic, traffic, None, "reply").await;
    let caller = fresh_auth(&fixture.host, &fixture.caller);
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

#[tokio::test]
async fn a_window_crossing_the_last_pass_runs_without_an_alarm_or_another_clock_step() {
    let fixture = Fixture::new().await;
    let runtime = runtime(&fixture).await;
    open_notice_window(&fixture, 36710).await;

    // Straddle the real cadence boundary. An arbitrary millisecond
    // deadline in the window itself would be rejected as corrupt.
    let due = at(now(&fixture), 15, 0, 0);
    assert_eq!(window_due(&runtime).await, vec![vec![stamp(due)]]);
    let start = due - chrono::Duration::milliseconds(200);
    set_now(&fixture, start);
    seed_workspace_drain(&runtime, &fixture.workspace, start).await;
    let before = callbacks(&runtime).await;
    let pass = runtime.hold_engine("beforeDueContinuation", "1").await;
    let reply = start_reply(&fixture, &runtime).await;
    runtime.until_held_engine(pass).await;
    assert_eq!(notices(&runtime).await, 0);
    let end = at(start, 0, 0, 400);
    set_now(&fixture, end);
    let _: bool = runtime
        .control("clock", &end.timestamp_millis())
        .await
        .unwrap();
    runtime.release_engine(pass).await;
    reply.await.unwrap();

    assert_eq!(notices(&runtime).await, 1);
    assert_eq!(callbacks(&runtime).await, before);
    assert_eq!(now(&fixture), end);
    let times: Vec<_> = runtime
        .due_unit_starts()
        .await
        .into_iter()
        .filter(|unit| unit.machine_kind == "notice_window")
        .map(|unit| unit.batch_start_unix_millis)
        .collect();
    assert_eq!(times, [end.timestamp_millis()]);
    fixture.host.close().await;
}

#[tokio::test]
async fn closing_a_pass_does_not_retry_its_failed_window() {
    let fixture = Fixture::new().await;
    let runtime = runtime(&fixture).await;
    open_notice_window(&fixture, 36720).await;

    let start = at(now(&fixture), 15, 0, 0);
    assert_eq!(window_due(&runtime).await, vec![vec![stamp(start)]]);
    set_now(&fixture, start);
    raw(
        &runtime,
        "DELETE FROM mail_notification_window_items",
        vec![],
    )
    .await;
    let pass = runtime.hold_engine("beforeDueContinuation", "1").await;
    let reply = start_reply(&fixture, &runtime).await;
    runtime.until_held_engine(pass).await;
    let end = at(start, 0, 0, 400);
    set_now(&fixture, end);
    let _: bool = runtime
        .control("clock", &end.timestamp_millis())
        .await
        .unwrap();
    runtime.release_engine(pass).await;
    reply.await.unwrap();

    let times: Vec<_> = runtime
        .due_unit_starts()
        .await
        .into_iter()
        .filter(|unit| unit.machine_kind == "notice_window")
        .map(|unit| unit.batch_start_unix_millis)
        .collect();
    assert_eq!(times, [start.timestamp_millis()]);
    let failures = count(
        &runtime,
        "SELECT COUNT(*) FROM engine_work_attempts WHERE machine_kind='notice_window' AND state='failing'",
        vec![],
    ).await;
    assert_eq!(failures, 1);
    assert_eq!(notices(&runtime).await, 0);
    assert_eq!(
        alarm_ms(&runtime).await,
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

    let start = now(&fixture);
    let before = callbacks(&runtime).await;
    let offset = runtime.due_unit_starts().await.len();
    let mut deadlines = Vec::new();
    for (step, workspace) in (0..).zip(&workspaces) {
        let due = at(start, 0, 0, step * 200);
        seed_workspace_drain(&runtime, workspace, due).await;
        deadlines.push((workspace.to_string(), due.timestamp_millis()));
    }
    let mut holds = Vec::new();
    for _ in 1..workspaces.len() {
        let pass = runtime.hold_engine("beforeDueContinuation", "1").await;
        holds.push(pass);
    }
    let reply = start_reply(&fixture, &runtime).await;
    for (step, pass) in (1..).zip(holds) {
        runtime.until_held_engine(pass).await;
        let next = at(start, 0, 0, step * 200);
        set_now(&fixture, next);
        let _: bool = runtime
            .control("clock", &next.timestamp_millis())
            .await
            .unwrap();
        runtime.release_engine(pass).await;
    }
    reply.await.unwrap();
    let starts: Vec<_> = runtime
        .due_unit_starts()
        .await
        .into_iter()
        .skip(offset)
        .filter(|unit| unit.machine_kind == "workspace_drain")
        .map(|unit| (unit.subject_key, unit.batch_start_unix_millis))
        .collect();
    assert_eq!(starts, deadlines);
    assert_eq!(callbacks(&runtime).await, before);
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
async fn an_alarm_wakes_a_claim_waiting_on_another_workspace() {
    let fixture = Fixture::new().await;
    let runtime = runtime(&fixture).await;
    let other = create_workspace(&fixture, 36741).await;

    let start = now(&fixture);
    let due = at(start, 0, 6, 0);
    seed_workspace_drain(&runtime, &other, due).await;
    let pause = serde_json::json!({"workspace":fixture.workspace,"point":"afterStoreApplied"});
    let _: bool = runtime.control("hold", &pause).await.unwrap();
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
    let _: bool = runtime.control("until-held", &pause).await.unwrap();
    let busy = at(start, 0, 5, 0);
    set_now(&fixture, busy);
    let _: bool = runtime
        .control("clock", &busy.timestamp_millis())
        .await
        .unwrap();
    let waiting = runtime
        .hold_engine("beforeDueContinuation", "waiting_for_turn")
        .await;
    let second = runtime.hold_engine("beforeDueContinuation", "2").await;
    let reply = start_reply(&fixture, &runtime).await;
    runtime.until_held_engine(waiting).await;
    let outstanding = |workspace: &m::WorkspaceId| {
        count(
            &runtime,
            "SELECT COUNT(*) FROM mail_workspace_drains WHERE workspace_id=? AND drain_due_at IS NOT NULL",
            vec![text(workspace)],
        )
    };
    assert_eq!(outstanding(&other).await, 1);
    runtime.release_engine(waiting).await;
    set_now(&fixture, due);
    let _: bool = runtime
        .control("clock", &due.timestamp_millis())
        .await
        .unwrap();
    runtime.after_event().await.unwrap();
    runtime.until_held_engine(second).await;
    assert_eq!(outstanding(&other).await, 0);
    assert_eq!(outstanding(&fixture.workspace).await, 1);
    assert!(!pending.is_finished());
    runtime.release_engine(second).await;
    let _: bool = runtime.control("release", &pause).await.unwrap();
    assert!(matches!(
        pending.await.unwrap().result,
        m::WorkspaceResult::Done(_)
    ));
    reply.await.unwrap();
    assert_eq!(outstanding(&fixture.workspace).await, 0);
    fixture.host.close().await;
}
