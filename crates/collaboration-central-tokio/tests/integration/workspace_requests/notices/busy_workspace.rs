//! V12 (P5 change 6) on the native host: the due batch's drain unit skips a
//! workspace whose turn a held write holds, so another request never waits on it.
use super::*;
use workspace_model::central_mail::{CentralMailOperation, CentralMailRequest, CentralMailResult};

async fn drain_due(
    runtime: &std::sync::Arc<
        collaboration_central_core::WorkspaceRuntime<
            collaboration_central_tokio::ObjectStorage,
            collaboration_central_tokio::TokioWorkspaceStores,
        >,
    >,
    workspace: &m::WorkspaceId,
) -> SqlValue {
    runtime
        .runtime()
        .statement_host()
        .read(Statement {
            sql: "SELECT drain_due_at FROM mail_workspace_drains WHERE workspace_id=?",
            args: vec![text(workspace)],
        })
        .await
        .unwrap()
        .rows[0][0]
        .clone()
}

#[tokio::test]
async fn a_held_write_on_one_workspace_never_delays_another_requests_reply() {
    let f = Fixture::new().await;
    let created = call(
        &f.host,
        &f.caller,
        None,
        9600,
        m::WorkspaceOperation::CreateWorkspace {
            name: name("Busy second workspace"),
        },
    )
    .await;
    let m::WorkspaceResult::Done(m::WorkspaceAnswer::WorkspaceCreated { workspace }) =
        created.result
    else {
        panic!("second workspace")
    };
    let other = workspace.workspace_id;
    let runtime = f.host.central(f.caller.organization_id()).await.unwrap();
    // The other workspace has a past drain due that only the due batch will drain.
    let past = (f.clock.utc_now() - chrono::Duration::seconds(1))
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    super::super::engine_v2_support::seed_workspace_drain(&runtime, &other, past.parse().unwrap())
        .await;

    // Write A commits in W1 and is held holding W1's turn, before its own drain.
    let mut held = runtime
        .runtime()
        .pause_points()
        .hold(&f.workspace, PausePoint::AfterStoreApplied);
    let pending = tokio::spawn({
        let runtime = runtime.clone();
        let caller = f.caller.clone();
        let workspace = f.workspace.clone();
        async move {
            runtime
                .request(
                    &caller,
                    m::WorkspaceRequest {
                        request_id: Some(id(9601)),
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
    held.until_held().await;
    let w1_due = drain_due(&runtime, &f.workspace).await;
    assert!(
        matches!(w1_due, SqlValue::Text(_)),
        "A set its +5 s backstop"
    );
    let start = f.clock.utc_now();
    f.set_utc(start + chrono::Duration::seconds(31)).await;

    // Unrelated request B is answered while A is held. The work after its reply drains the
    // other workspace and then waits for A's turn.
    let mut waiting_for_a = runtime
        .runtime()
        .pause_points()
        .hold_engine(PausePoint::BeforeDueContinuation, "waiting_for_turn");
    let reply = f
        .host
        .request_central(
            &f.caller,
            CentralMailRequest {
                request_id: id(9602),
                operation: CentralMailOperation::SendMessage {
                    to: session(&f.caller),
                    body: "unrelated".to_owned().try_into().unwrap(),
                    delivery: workspace_model::central_mail::MessageDelivery::Auto,
                    reply_to: None,
                    sent_at: "2100-01-01T00:00:00Z".parse().unwrap(),
                },
            },
        )
        .await
        .unwrap();

    assert!(matches!(reply, CentralMailResult::Done(_)), "{reply:?}");
    waiting_for_a.until_held().await;
    assert_eq!(
        drain_due(&runtime, &f.workspace).await,
        w1_due,
        "the busy workspace was skipped: its drain_due_at stays"
    );
    assert_eq!(
        drain_due(&runtime, &other).await,
        SqlValue::Null,
        "other due workspaces drain"
    );
    let records = runtime
        .runtime()
        .statement_host()
        .read(Statement {
            sql: "SELECT COUNT(*) FROM engine_work_attempts WHERE machine_kind='workspace_drain'",
            args: vec![],
        })
        .await
        .unwrap();
    assert_eq!(
        records.rows,
        vec![vec![SqlValue::Integer(0.try_into().unwrap())]],
        "a skipped workspace is not a failure"
    );
    waiting_for_a.release();
    held.release();
    assert!(matches!(
        pending.await.unwrap().result,
        m::WorkspaceResult::Done(_)
    ));
    assert_eq!(
        drain_due(&runtime, &f.workspace).await,
        SqlValue::Null,
        "A's own drain drains W1 once released"
    );
    runtime.runtime().until_reply_drains_settle().await;
    super::super::engine_v2_support::assert_drain_parity(&f).await;
    f.host.close().await;
}
