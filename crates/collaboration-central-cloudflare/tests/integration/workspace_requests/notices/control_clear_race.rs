//! R3/R4 and P5 change 5 on the workerd host (code review C3): a due drain
//! unit's success clears only the control record it saw at its gate, so a
//! request-drain failure written after that gate survives.
use super::super::engine_evidence::{
    assert_fixture_attempt_ids_are_uuid_v7, witness_fixture_attempt_ids,
};
use super::super::engine_v2_support::{next_mark, now, raw, rows, runtime, set_now, whole_record};
use super::*;
use collaboration_central_core::engine_probe::InstanceKey;
use fleet_runtime::{EngineCommitFault, EngineCommitFaultKind};

const DRAINS: &str = "workspace_drain";

#[tokio::test]
async fn an_older_drain_success_never_clears_a_newer_request_drain_failure() {
    let mut f = Fixture::new().await;
    witness_fixture_attempt_ids(&f).await;
    f.area(9900).await;
    let created = call(
        &f.host,
        &f.caller,
        None,
        9901,
        m::WorkspaceOperation::CreateWorkspace {
            name: name("Late failing workspace"),
        },
    )
    .await;
    let m::WorkspaceResult::Done(m::WorkspaceAnswer::WorkspaceCreated { workspace }) =
        created.result
    else {
        panic!("second workspace: {created:?}")
    };
    let late = workspace.workspace_id;
    let runtime = runtime(&f).await;
    raw(
        &runtime,
        collaboration_central_conformance::REPLACE_FIXTURE_ALLOWANCES_SQL,
        vec![
            text(serde_json::to_string(&[&f.workspace, &late]).unwrap()),
            text(f.caller.caller.machine_id()),
        ],
    )
    .await;
    let at = next_mark(now(&f));
    super::super::engine_v2_support::seed_workspace_drain(
        &runtime,
        &f.workspace,
        at - chrono::Duration::seconds(1),
    )
    .await;
    assert!(
        whole_record(&runtime, DRAINS, late.as_str())
            .await
            .is_empty()
    );
    assert!(
        whole_record(&runtime, DRAINS, f.workspace.as_str())
            .await
            .is_empty(),
        "the due drain's gate sees no record"
    );

    // Due drain A drains the fixture workspace and is held after its success,
    // before it clears the record it observed (none).
    let held = runtime.hold_engine("beforeControlClear", DRAINS).await;
    set_now(&f, at);
    f.caller = super::super::support::fresh_auth(&f.host, &f.caller);
    let batch = tokio::spawn({
        let runtime = runtime.clone();
        async move { runtime.after_event().await }
    });
    runtime.until_held_engine(held).await;

    // A write in the same workspace commits; its own immediate drain fails and
    // records the workspace's failure.
    runtime
        .statement_host()
        .inject_engine_commit_fault(EngineCommitFault {
            key: InstanceKey(f.workspace.to_string()),
            kind: EngineCommitFaultKind::DatabaseCode(19),
        })
        .await;
    let write = call(
        &f.host,
        &f.caller,
        Some(f.workspace.clone()),
        9902,
        m::WorkspaceOperation::CreateArea {
            name: name("Late write"),
            description: "Test description".to_owned().try_into().unwrap(),
        },
    )
    .await;
    assert!(
        matches!(write.result, m::WorkspaceResult::Done(_)),
        "{write:?}"
    );
    let newer = whole_record(&runtime, DRAINS, f.workspace.as_str()).await;
    assert_eq!(newer.len(), 1, "the request drain failure is recorded");
    assert_eq!(newer[0][3], text("failing"));

    runtime.release_engine(held).await;
    batch.await.unwrap().unwrap();
    assert_eq!(
        whole_record(&runtime, DRAINS, f.workspace.as_str()).await,
        newer,
        "the newer record, its next try and its history survive the older success"
    );
    assert!(
        matches!(
            rows(
                &runtime,
                "SELECT drain_due_at FROM mail_workspace_drains WHERE workspace_id=?",
                vec![text(&f.workspace)],
            )
            .await[0][0],
            SqlValue::Text(_)
        ),
        "the same workspace is still undrained"
    );
    assert!(
        whole_record(&runtime, DRAINS, late.as_str())
            .await
            .is_empty()
    );
    super::super::engine_v2_support::assert_drain_parity(&f).await;
    assert_fixture_attempt_ids_are_uuid_v7(
        &f,
        "an_older_drain_success_never_clears_a_newer_request_drain_failure",
        &[],
    )
    .await;
    f.host.close().await;
}
