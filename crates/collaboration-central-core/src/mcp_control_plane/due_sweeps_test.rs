//! The two MCP deadline sweeps on real SQLite (V3), and the checked due-list
//! witnesses for the SQL the Engine reads them through.
use super::McpSweepOutcome;
use super::call_fixtures::{KEY, approve, org_world, pending};
use super::test_fixtures::{ALICE, QUINN, W, at};
use central_link_protocol::mcp_control_plane_rpc::{
    McpPortalRefusal, McpPortalReply, McpSettleOutcome,
};
use serde_json::json;
use workspace_model::mcp_control_plane::{McpAuditOutcome, McpNotDispatchedReason};

#[test]
fn the_mcp_due_lists_describe_their_owner_queries() {
    let _ = fleet_engine::check_timed_due_list!(McpToolApprovals);
    let _ = fleet_engine::check_timed_due_list!(McpOperations);
}

/// V3: approved while the stock client was away, the consume deadline sweeps
/// it expired and closes its operation not-dispatched; a later identical call
/// is fresh and cannot consume the stale approval.
#[tokio::test]
async fn the_consume_deadline_sweep_expires_an_unconsumed_approval() {
    let world = org_world().await;
    let plane = world.plane();
    let alice = world.person_caller(ALICE, W);
    let call = pending(
        &plane
            .evaluate_and_start(
                &alice,
                "linear__create_issue",
                json!({"title": "Bug"}),
                None,
                at(10),
            )
            .await
            .unwrap()
            .reply,
    );
    approve(&world, &call.approval, QUINN, 20).await;
    assert_eq!(
        world.store.count("SELECT count(*) FROM engine_due_entries WHERE work_kind='mcp_tool_approval' AND occurrence_ms IS NOT NULL").await,
        1
    );
    assert_eq!(
        plane
            .sweep_due_tool_approval(&call.approval, at(20 + 600_000 - 1))
            .await
            .unwrap(),
        McpSweepOutcome::Stale
    );
    assert_eq!(
        plane
            .sweep_due_tool_approval(&call.approval, at(20 + 600_000))
            .await
            .unwrap(),
        McpSweepOutcome::Applied
    );
    assert_eq!(
        plane
            .poll_decision(&call.operation, &call.token, at(600_100))
            .await
            .unwrap(),
        McpPortalReply::NotDispatched {
            operation_id: call.operation.clone(),
            reason: McpNotDispatchedReason::Expired
        }
    );
    assert_eq!(
        world
            .store
            .count("SELECT count(*) FROM engine_due_entries WHERE work_kind='mcp_tool_approval'")
            .await,
        0
    );
    let fresh = pending(
        &plane
            .evaluate_and_start(
                &alice,
                "linear__create_issue",
                json!({"title": "Bug"}),
                None,
                at(600_200),
            )
            .await
            .unwrap()
            .reply,
    );
    assert_ne!(fresh.approval, call.approval);
}

/// V3: an armed dispatch that never settles is swept ambiguous at +60s and a
/// late settle is refused; a settle in time completes and a Router reconnect
/// reads the bounded result, while a stock repeat runs fresh.
#[tokio::test]
async fn the_armed_deadline_sweep_ends_ambiguous_and_completion_serves_reconnects() {
    let world = org_world().await;
    let plane = world.plane();
    let session = world.session_caller();
    let armed = plane
        .evaluate_and_start(&session, "linear__list", json!({}), None, at(10))
        .await
        .unwrap()
        .reply;
    let McpPortalReply::Armed { dispatch } = armed else {
        panic!("{armed:?}")
    };
    assert_eq!(
        plane
            .sweep_due_operation(&dispatch.operation_id, at(10 + 60_000))
            .await
            .unwrap(),
        McpSweepOutcome::Applied
    );
    let late = plane
        .settle_operation(
            &dispatch.operation_id,
            &dispatch.dispatch_lease_id,
            McpSettleOutcome::Completed {
                result: json!({"ok": true}),
            },
            at(10 + 60_001),
        )
        .await
        .unwrap();
    assert_eq!(
        late,
        McpPortalReply::Refused {
            reason: McpPortalRefusal::AlreadyAmbiguous
        }
    );
    assert_eq!(
        super::operation_rows::read_audit_outcomes(&world.store, &dispatch.operation_id)
            .await
            .unwrap(),
        [McpAuditOutcome::Armed, McpAuditOutcome::Ambiguous],
        "a late settle appends nothing"
    );

    let key = Some(KEY.parse().unwrap());
    let keyed = plane
        .evaluate_and_start(
            &session,
            "linear__list",
            json!({"q": 1}),
            key.clone(),
            at(100),
        )
        .await
        .unwrap()
        .reply;
    let McpPortalReply::Armed { dispatch } = keyed else {
        panic!("{keyed:?}")
    };
    assert_eq!(
        plane
            .settle_operation(
                &dispatch.operation_id,
                &dispatch.dispatch_lease_id,
                McpSettleOutcome::Completed {
                    result: json!({"rows": [1]})
                },
                at(200)
            )
            .await
            .unwrap(),
        McpPortalReply::Settled {
            operation_id: dispatch.operation_id.clone()
        }
    );
    assert_eq!(
        plane
            .evaluate_and_start(&session, "linear__list", json!({"q": 1}), key, at(300))
            .await
            .unwrap()
            .reply,
        McpPortalReply::Completed {
            operation_id: dispatch.operation_id.clone(),
            result_json: json!({"rows": [1]})
        }
    );
    let stock = plane
        .evaluate_and_start(&session, "linear__list", json!({"q": 1}), None, at(400))
        .await
        .unwrap()
        .reply;
    let McpPortalReply::Armed { dispatch: fresh } = stock else {
        panic!("{stock:?}")
    };
    assert_ne!(fresh.operation_id, dispatch.operation_id);
}
