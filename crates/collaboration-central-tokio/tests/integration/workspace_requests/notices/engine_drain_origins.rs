//! V2 error origin on the native host: each drain-unit outcome forced
//! separately, then mixed across two workspaces. A catch-all mapping fails these.
use super::super::engine_evidence::{
    assert_fixture_attempt_ids_are_uuid_v7, witness_fixture_attempt_ids,
};
use super::super::engine_v2_support::{
    EngineObservations, alarm_ms, next_mark, raw, record, rows, runtime, set_wake, stamp,
    wake_messages,
};
use super::*;
use collaboration_central_core::engine_probe::InstanceKey;
use fleet_runtime::{EngineCommitFault, EngineCommitFaultKind};

const DRAINS: &str = "workspace_drain";

async fn second_workspace(f: &Fixture, request: u32) -> m::WorkspaceId {
    let reply = call(
        &f.host,
        &f.caller,
        None,
        request,
        m::WorkspaceOperation::CreateWorkspace {
            name: name(&format!("Origin workspace {request}")),
        },
    )
    .await;
    let m::WorkspaceResult::Done(m::WorkspaceAnswer::WorkspaceCreated { workspace }) = reply.result
    else {
        panic!("second workspace: {reply:?}")
    };
    workspace.workspace_id
}
/// Makes a workspace's drain due at `due` (inserting its row if needed).
async fn drain_due_at(f: &Fixture, workspace: &m::WorkspaceId, due: chrono::DateTime<chrono::Utc>) {
    super::super::engine_v2_support::seed_workspace_drain(&runtime(f).await, workspace, due).await;
}
async fn drain_row(f: &Fixture, workspace: &m::WorkspaceId) -> Vec<SqlValue> {
    rows(
        &runtime(f).await,
        "SELECT drained_through_position,drain_due_at FROM mail_workspace_drains WHERE workspace_id=?",
        vec![text(workspace)],
    )
    .await
    .remove(0)
}
fn leak(sql: String) -> &'static str {
    Box::leak(sql.into_boxed_str())
}
/// A real unique index the drain's own cursor update violates for the listed
/// workspaces: an idle third workspace's row already holds the `updated_at`
/// the drain writes.
async fn collide_drain_updates(
    f: &Fixture,
    request: u32,
    workspaces: &[&m::WorkspaceId],
    at: chrono::DateTime<chrono::Utc>,
) {
    let holder = second_workspace(f, request).await;
    let runtime = runtime(f).await;
    raw(
        &runtime,
        "INSERT INTO mail_workspace_drains(workspace_id,drained_through_position,drain_due_at,created_at,updated_at) VALUES (?,0,NULL,?,?) ON CONFLICT(workspace_id) DO UPDATE SET drain_due_at=NULL,updated_at=excluded.updated_at",
        vec![text(&holder), stamp(at), stamp(at)],
    )
    .await;
    let mut members: Vec<String> = workspaces.iter().map(|w| format!("'{w}'")).collect();
    members.push(format!("'{holder}'"));
    raw(
        &runtime,
        leak(format!(
            "CREATE UNIQUE INDEX drain_updated_once ON mail_workspace_drains(updated_at) WHERE workspace_id IN ({})",
            members.join(",")
        )),
        vec![],
    )
    .await;
}
struct Case {
    fixture: Fixture,
    wake: String,
    at: chrono::DateTime<chrono::Utc>,
}
/// A due drain for the fixture workspace and a healthy wake in the same batch.
async fn case() -> Case {
    let fixture = Fixture::new().await;
    witness_fixture_attempt_ids(&fixture).await;
    fixture.area(8600).await;
    let at = next_mark(fixture.clock.utc_now());
    drain_due_at(
        &fixture,
        &fixture.workspace,
        at - chrono::Duration::seconds(1),
    )
    .await;
    let wake = set_wake(&fixture, 8601, at, "batch wake").await;
    Case { fixture, wake, at }
}
async fn run(case: &Case) {
    case.fixture.set_utc(case.at).await;
    runtime(&case.fixture).await.after_event().await.unwrap();
}
async fn fault(f: &Fixture, workspace: &m::WorkspaceId, kind: EngineCommitFaultKind) {
    runtime(f)
        .await
        .runtime()
        .statement_host()
        .inject_engine_commit_fault(EngineCommitFault {
            key: InstanceKey(workspace.to_string()),
            kind,
        });
}

#[tokio::test]
async fn a_workspace_store_outage_is_recorded_naming_the_workspace_and_the_batch_continues() {
    let observations = EngineObservations::default();
    let _capture = observations.install();
    let case = case().await;
    let f = &case.fixture;
    f.workspace_execute(
        "ALTER TABLE workspace_changes RENAME TO outage_changes",
        vec![],
        central_storage::RowExpectation::Any,
    )
    .await;

    run(&case).await;

    let runtime = runtime(f).await;
    assert_eq!(
        wake_messages(&runtime, &case.wake).await,
        1,
        "the rest of the batch continues"
    );
    assert_eq!(
        record(&runtime, DRAINS, f.workspace.as_str()).await[0][..4],
        [
            text("failing"),
            SqlValue::Integer(1.try_into().unwrap()),
            stamp(case.at + chrono::Duration::minutes(5)),
            text("other_store_unavailable")
        ]
    );
    let observed = observations.for_key(f.workspace.as_str());
    assert_eq!(observed.len(), 1);
    assert_eq!(observed[0].kind, DRAINS);
    assert!(
        observed[0].workspaces.contains(f.workspace.as_str()),
        "{observed:?}"
    );
    assert_fixture_attempt_ids_are_uuid_v7(
        f,
        "a_workspace_store_outage_is_recorded_naming_the_workspace_and_the_batch_continues",
        &[],
    )
    .await;
    f.host.close().await;
}

#[tokio::test]
async fn central_down_on_the_drain_batch_records_nothing_and_rearms() {
    let case = case().await;
    let f = &case.fixture;
    let before = drain_row(f, &f.workspace).await;
    fault(f, &f.workspace, EngineCommitFaultKind::Unavailable).await;

    run(&case).await;

    let runtime = runtime(f).await;
    assert!(
        !runtime
            .runtime()
            .statement_host()
            .engine_commit_fault_pending(),
        "the drain batch met the fault"
    );
    assert!(
        record(&runtime, DRAINS, f.workspace.as_str())
            .await
            .is_empty(),
        "CentralDown: no record"
    );
    assert_eq!(drain_row(f, &f.workspace).await, before, "nothing drained");
    let rearm = alarm_ms(&runtime).expect("the re-arm is attempted and published");
    assert!(rearm > case.at.timestamp_millis());
    f.set_utc(chrono::DateTime::from_timestamp_millis(rearm).unwrap())
        .await;
    runtime.after_event().await.unwrap();
    assert_eq!(
        drain_row(f, &f.workspace).await[1],
        SqlValue::Null,
        "drained once central is back"
    );
    assert_fixture_attempt_ids_are_uuid_v7(
        f,
        "central_down_on_the_drain_batch_records_nothing_and_rearms",
        &[],
    )
    .await;
    f.host.close().await;
}

#[tokio::test]
async fn rejected_and_uncertain_and_guard_failed_drain_batches_each_take_their_own_outcome() {
    for (kind, expected) in [
        (
            EngineCommitFaultKind::DatabaseCode(19),
            Some("statement_rejected"),
        ),
        (EngineCommitFaultKind::NotAppliedAnswerLost, None),
        (EngineCommitFaultKind::GuardFailed, None),
    ] {
        let case = case().await;
        let f = &case.fixture;
        let before = drain_row(f, &f.workspace).await;
        fault(f, &f.workspace, kind.clone()).await;

        run(&case).await;

        let runtime = runtime(f).await;
        assert!(
            !runtime
                .runtime()
                .statement_host()
                .engine_commit_fault_pending(),
            "{kind:?}: met"
        );
        assert_eq!(wake_messages(&runtime, &case.wake).await, 1, "{kind:?}");
        let found = record(&runtime, DRAINS, f.workspace.as_str()).await;
        match expected {
            Some(_) => assert_eq!(
                found[0][..2],
                [text("failing"), SqlValue::Integer(1.try_into().unwrap())],
                "{kind:?}"
            ),
            None => assert!(found.is_empty(), "{kind:?}: not a failure, no record"),
        }
        if let Some(class) = expected {
            assert_eq!(found[0][3], text(class), "{kind:?}");
        }
        assert_eq!(
            drain_row(f, &f.workspace).await,
            before,
            "{kind:?}: nothing committed"
        );
        assert_fixture_attempt_ids_are_uuid_v7(
            f,
            "rejected_and_uncertain_and_guard_failed_drain_batches_each_take_their_own_outcome",
            &[],
        )
        .await;
        f.host.close().await;
    }
}

#[tokio::test]
async fn a_unique_constraint_on_the_drain_batch_is_recorded_as_constraint_violated() {
    let case = case().await;
    let f = &case.fixture;
    collide_drain_updates(f, 8630, &[&f.workspace], case.at).await;
    let before = drain_row(f, &f.workspace).await;

    run(&case).await;

    let runtime = runtime(f).await;
    let found = record(&runtime, DRAINS, f.workspace.as_str()).await;
    assert_eq!(
        found[0][..2],
        [text("failing"), SqlValue::Integer(1.try_into().unwrap())]
    );
    assert_eq!(found[0][3], text("constraint_violated"));
    assert!(
        matches!(&found[0][4], SqlValue::Text(detail) if detail.contains("unique")),
        "the record names the constraint: {:?}",
        found[0][4]
    );
    assert_eq!(drain_row(f, &f.workspace).await, before);
    assert_eq!(wake_messages(&runtime, &case.wake).await, 1);
    assert_fixture_attempt_ids_are_uuid_v7(
        f,
        "a_unique_constraint_on_the_drain_batch_is_recorded_as_constraint_violated",
        &[],
    )
    .await;
    f.host.close().await;
}

#[tokio::test]
async fn remote_down_never_masks_central_down_across_two_workspaces() {
    let case = case().await;
    let f = &case.fixture;
    let other = second_workspace(f, 8610).await;
    drain_due_at(f, &other, case.at - chrono::Duration::milliseconds(500)).await;
    f.workspace_execute(
        "ALTER TABLE workspace_changes RENAME TO outage_changes",
        vec![],
        central_storage::RowExpectation::Any,
    )
    .await;
    fault(f, &other, EngineCommitFaultKind::Unavailable).await;

    run(&case).await;

    let runtime = runtime(f).await;
    assert!(
        !runtime
            .runtime()
            .statement_host()
            .engine_commit_fault_pending(),
        "W2 met central down"
    );
    assert!(
        record(&runtime, DRAINS, other.as_str()).await.is_empty(),
        "no charge for CentralDown"
    );
    assert_eq!(
        record(&runtime, DRAINS, f.workspace.as_str()).await[0][3],
        text("other_store_unavailable")
    );
    assert_fixture_attempt_ids_are_uuid_v7(
        f,
        "remote_down_never_masks_central_down_across_two_workspaces",
        &[],
    )
    .await;
    f.host.close().await;
}

#[tokio::test]
async fn a_committed_workspace_stays_committed_when_another_violates_a_constraint() {
    let observations = EngineObservations::default();
    let _capture = observations.install();
    let case = case().await;
    let f = &case.fixture;
    let other = second_workspace(f, 8620).await;
    drain_due_at(f, &other, case.at - chrono::Duration::milliseconds(500)).await;
    collide_drain_updates(f, 8631, &[&other], case.at).await;
    let other_before = drain_row(f, &other).await;

    run(&case).await;

    let runtime = runtime(f).await;
    assert_eq!(
        drain_row(f, &f.workspace).await[1],
        SqlValue::Null,
        "W1 stays committed"
    );
    assert_eq!(drain_row(f, &other).await, other_before, "W2 rolled back");
    assert!(
        record(&runtime, DRAINS, f.workspace.as_str())
            .await
            .is_empty()
    );
    let found = record(&runtime, DRAINS, other.as_str()).await;
    assert_eq!(found[0][3], text("constraint_violated"));
    let observed = observations.for_key(other.as_str());
    assert_eq!(observed.len(), 1);
    assert_eq!(observed[0].class, "constraint_violated");
    assert!(
        observed[0].workspaces.contains(other.as_str()),
        "names W2: {observed:?}"
    );
    assert!(
        !observed[0].workspaces.contains(f.workspace.as_str()),
        "not W1: {observed:?}"
    );
    assert_fixture_attempt_ids_are_uuid_v7(
        f,
        "a_committed_workspace_stays_committed_when_another_violates_a_constraint",
        &[],
    )
    .await;
    f.host.close().await;
}

#[tokio::test]
async fn retired_drain_leaves_both_healthy_paths_running() {
    let mut f = Fixture::new().await;
    f.area(8710).await;
    let bad = second_workspace(&f, 8711).await;
    let runtime = runtime(&f).await;
    let _driver = runtime
        .runtime()
        .pause_points()
        .hold_engine(PausePoint::BeforeDriveGuard, "driver");
    let first = next_mark(f.clock.utc_now());
    drain_due_at(&f, &bad, first).await;
    raw(
        &runtime,
        "UPDATE mail_workspace_drains SET drained_through_position='bad' WHERE workspace_id=?",
        vec![text(&bad)],
    )
    .await;
    f.set_utc(first).await;
    runtime.after_event().await.unwrap();
    let failure = record(&runtime, DRAINS, bad.as_str()).await;
    assert_eq!(failure[0][0], text("failing"));
    assert_eq!(failure[0][2], stamp(first + chrono::Duration::minutes(5)));
    assert_eq!(failure[0][3], text("corrupt_row"));
    assert!(record(&runtime, "engine_source", DRAINS).await.is_empty());
    super::super::engine_v2_support::assert_drain_parity(&f).await;

    let retire_at = first + chrono::Duration::days(60);
    f.set_utc(retire_at).await;
    f.relocate_authority(retire_at).await;
    runtime.after_event().await.unwrap();
    let retired = record(&runtime, DRAINS, bad.as_str()).await;
    assert_eq!(retired[0][0], text("retired"));
    let due = retire_at + chrono::Duration::minutes(5);
    drain_due_at(&f, &f.workspace, due).await;
    f.set_utc(due).await;
    runtime.after_event().await.unwrap();
    let drained = drain_row(&f, &f.workspace).await;
    assert_eq!(drained[1], SqlValue::Null);
    f.area(8712).await;
    let immediate = drain_row(&f, &f.workspace).await;
    assert_ne!(immediate[0], drained[0]);
    assert_eq!(immediate[1], SqlValue::Null);
    assert_eq!(record(&runtime, DRAINS, bad.as_str()).await, retired);
    assert!(
        record(&runtime, DRAINS, f.workspace.as_str())
            .await
            .is_empty()
    );
    assert!(record(&runtime, "engine_source", DRAINS).await.is_empty());
    super::super::engine_v2_support::assert_drain_parity(&f).await;
    f.host.close().await;
}

#[tokio::test]
async fn damaged_drain_rows_charge_only_the_named_subject() {
    for (damage, statement) in [
        (
            "above range",
            "UPDATE engine_due_entries SET effective_due_ms=9223372036855 WHERE work_kind='workspace_drain' AND subject_key=?",
        ),
        (
            "fractional",
            "UPDATE engine_due_entries SET effective_due_ms=effective_due_ms+0.5 WHERE work_kind='workspace_drain' AND subject_key=?",
        ),
        (
            "invalid key",
            "UPDATE engine_due_entries SET subject_key='not-a-uuid' WHERE work_kind='workspace_drain' AND subject_key=?",
        ),
        (
            "cursor",
            "UPDATE mail_workspace_drains SET drained_through_position='bad' WHERE workspace_id=?",
        ),
    ] {
        let f = Fixture::new().await;
        f.area(8720).await;
        let bad = second_workspace(&f, 8721).await;
        let runtime = runtime(&f).await;
        let _driver = runtime
            .runtime()
            .pause_points()
            .hold_engine(PausePoint::BeforeDriveGuard, "driver");
        let due = next_mark(f.clock.utc_now());
        drain_due_at(&f, &bad, due - chrono::Duration::seconds(1)).await;
        drain_due_at(&f, &f.workspace, due).await;
        raw(&runtime, statement, vec![text(&bad)]).await;
        f.set_utc(due).await;
        runtime.after_event().await.unwrap();

        let charged = if damage == "invalid key" {
            "not-a-uuid"
        } else {
            bad.as_str()
        };
        let attempt = record(&runtime, DRAINS, charged).await;
        assert_eq!(attempt.len(), 1, "{damage}: {attempt:?}");
        assert_eq!(attempt[0][3], text("corrupt_row"), "{damage}");
        assert_eq!(
            drain_row(&f, &f.workspace).await[1],
            SqlValue::Null,
            "{damage}"
        );
        assert!(
            record(&runtime, DRAINS, f.workspace.as_str())
                .await
                .is_empty()
        );
        assert!(record(&runtime, "engine_source", DRAINS).await.is_empty());
        f.host.close().await;
    }
}

#[tokio::test]
async fn stale_drains_respect_the_per_kind_cap_and_clear_their_attempts() {
    let f = Fixture::new().await;
    let runtime = runtime(&f).await;
    let _driver = runtime
        .runtime()
        .pause_points()
        .hold_engine(PausePoint::BeforeDriveGuard, "driver");
    let due = next_mark(f.clock.utc_now());
    let cap = central_engine_model::DueBatchPolicy::DEFAULT.per_kind_cap;
    raw(&runtime,"WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<?1)
        INSERT INTO engine_due_entries SELECT printf('019f0000-0000-7000-8000-%012x',i),'workspace_drain','item',printf('019f0000-0000-7000-8001-%012x',i),?2,?2,?2,?3,?3 FROM n",
        vec![super::super::engine_v2_support::integer(i64::try_from(cap+1).unwrap()),super::super::engine_v2_support::integer(due.timestamp_millis()),stamp(due)]).await;
    let first = "019f0000-0000-7000-8001-000000000001";
    raw(&runtime,"INSERT INTO engine_work_attempts VALUES ('019f0000-0000-7000-8002-000000000001','workspace_drain',?1,'failing',1,?2,'corrupt_row','mail_workspace_drains.drained_through_position',?3,?3,NULL,?3,?3)",
        vec![text(first),stamp(due),stamp(due-chrono::Duration::minutes(5))]).await;
    f.set_utc(due).await;
    let remaining = "SELECT subject_key FROM engine_due_entries WHERE work_kind='workspace_drain' AND entry_role='item'";
    super::super::mail::engine_event_support::observe_passes(
        &runtime,
        1,
        runtime.after_event(),
        async |_| {
            assert_eq!(
                rows(&runtime, remaining, vec![]).await,
                [[text(format!("019f0000-0000-7000-8001-{:012x}", cap + 1))]]
            );
            assert!(record(&runtime, DRAINS, first).await.is_empty());
        },
    )
    .await
    .unwrap();
    assert!(rows(&runtime, remaining, vec![]).await.is_empty());
    super::super::engine_v2_support::assert_drain_parity(&f).await;
    f.host.close().await;
}
