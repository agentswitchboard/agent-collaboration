//! R3/R4 and P5 change 5 on the workerd host (code review C3): a due drain
//! unit holds its workspace's turn until it has cleared its own control record,
//! so a write in that workspace commits after the clear, and the failure of the
//! write's own drain stays.
use super::super::engine_evidence::{
    assert_fixture_attempt_ids_are_uuid_v7, witness_fixture_attempt_ids,
};
use super::super::engine_v2_support::{next_mark, now, raw, rows, runtime, set_now, whole_record};
use super::*;
use collaboration_central_core::engine_probe::InstanceKey;
use fleet_runtime::{EngineCommitFault, EngineCommitFaultKind};

const DRAINS: &str = "workspace_drain";

#[tokio::test]
async fn a_write_that_waits_for_a_due_drains_clear_keeps_its_own_drain_failure() {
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
    // before it clears the record it observed (none). It still holds the
    // workspace's turn.
    let held = runtime.hold_engine("beforeControlClear", DRAINS).await;
    set_now(&f, at);
    f.caller = super::super::support::fresh_auth(&f.host, &f.caller);
    let batch = tokio::spawn({
        let runtime = runtime.clone();
        async move { runtime.after_event().await }
    });
    runtime.until_held_engine(held).await;

    // A write in the same workspace waits for that turn; the drain is released
    // once the write is seen waiting. It commits after the drain's clear; its own immediate drain fails
    // and records the workspace's failure.
    runtime
        .statement_host()
        .inject_engine_commit_fault(EngineCommitFault {
            key: InstanceKey(f.workspace.to_string()),
            kind: EngineCommitFaultKind::DatabaseCode(19),
        })
        .await;
    let (write, ()) = tokio::join!(
        call(
            &f.host,
            &f.caller,
            Some(f.workspace.clone()),
            9902,
            m::WorkspaceOperation::CreateArea {
                name: name("Late write"),
                description: "Test description".to_owned().try_into().unwrap(),
            },
        ),
        async {
            let _: bool = runtime
                .control(
                    "until-waiting",
                    &serde_json::json!({"workspace":f.workspace,"count":1}),
                )
                .await
                .unwrap();
            assert!(
                whole_record(&runtime, DRAINS, f.workspace.as_str())
                    .await
                    .is_empty(),
                "the write waits for the turn, so its drain has not failed yet"
            );
            runtime.release_engine(held).await;
            batch.await.unwrap().unwrap();
        }
    );
    assert!(
        matches!(write.result, m::WorkspaceResult::Done(_)),
        "{write:?}"
    );
    let record = whole_record(&runtime, DRAINS, f.workspace.as_str()).await;
    assert_eq!(
        record.len(),
        1,
        "the write's own drain failure stays after the due drain's clear"
    );
    assert_eq!(record[0][3], text("failing"));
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
        "a_write_that_waits_for_a_due_drains_clear_keeps_its_own_drain_failure",
        &[],
    )
    .await;
    f.host.close().await;
}
