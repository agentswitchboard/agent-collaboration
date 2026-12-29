//! D13 and R5 on real SQLite, before any sweep runs: a stock retry joins an
//! approval only while it is still eligible (F2), a keyed retry past its
//! deadline answers as its operation ended, and a key reused for a different
//! tool or account conflicts while a key in another workspace never crosses.
use super::MCP_APPROVAL_PENDING_TTL_MS;
use super::call_fixtures::{KEY, approve, org_world, pending};
use super::operation_rows::{read_audit_outcomes, read_operation};
use super::test_fixtures::{ALICE, QUINN, W, W2, World, at};
use super::tool_approval_rows::read_tool_approval;
use super::{StartedToolCall, VerifiedMcpCaller};
use central_link_protocol::mcp_control_plane_rpc::{
    AccountOwnership, McpPersonRefusal, McpPersonReply, McpPortalRefusal, McpPortalReply,
    ToolRuleSetting,
};
use serde_json::json;
use workspace_ids::RequestId;
use workspace_model::mcp_control_plane::{
    AttachmentSubjectPolicy, McpAuditOutcome, McpNotDispatchedReason,
};
use workspace_rules::mcp_operation_machine::McpOperationStatus;
use workspace_rules::mcp_tool_approval_machine::{
    MCP_APPROVAL_CONSUME_WINDOW_MS, McpToolApprovalStatus,
};

async fn start(
    world: &World,
    caller: &VerifiedMcpCaller,
    exposed: &str,
    key: Option<RequestId>,
    now_ms: i64,
) -> StartedToolCall {
    world
        .plane()
        .evaluate_and_start(caller, exposed, json!({"title": "Bug"}), key, at(now_ms))
        .await
        .unwrap()
}

fn key() -> Option<RequestId> {
    Some(KEY.parse().unwrap())
}

async fn mcp_approvals(world: &World) -> i64 {
    world
        .store
        .count("SELECT count(*) FROM durable_action_approvals WHERE kind='mcp_tool_call'")
        .await
}

/// initiative/D163: the hour starts when the card is raised, even if the caller retries.
#[tokio::test]
async fn a_connected_tool_approval_waits_one_hour_for_a_person() {
    let world = org_world().await;
    let alice = world.person_caller(ALICE, W);
    let session = world.session_caller();
    let tool = "linear__create_issue";
    let deadline = 10 + 60 * 60_000;
    let first = start(&world, &alice, tool, None, 10).await;
    let second = start(&world, &session, tool, key(), 10).await;
    for call in [&first, &second] {
        assert_eq!(call.raised.as_ref().unwrap().expires_at, at(deadline));
    }
    let timely = pending(&first.reply);
    let unanswered = pending(&second.reply);
    assert_ne!(timely.approval, unanswered.approval);

    let retry = start(&world, &alice, tool, None, 10 + 15 * 60_000).await;
    assert!(retry.raised.is_none());
    assert!(matches!(
        retry.reply,
        McpPortalReply::Pending { approval_id, operation_id, expires_at, .. }
            if approval_id == timely.approval
                && operation_id == timely.operation
                && expires_at == at(deadline + MCP_APPROVAL_CONSUME_WINDOW_MS)
    ));
    assert_eq!(mcp_approvals(&world).await, 2);
    assert!(matches!(
        approve(&world, &timely.approval, QUINN, 10 + 59 * 60_000).await,
        McpPersonReply::Approval { .. }
    ));
    assert!(matches!(
        read_tool_approval(&world.store, &timely.approval)
            .await
            .unwrap()
            .unwrap()
            .status,
        McpToolApprovalStatus::ApprovedUnconsumed { .. }
    ));

    let expired = start(&world, &session, tool, key(), deadline).await;
    assert!(expired.raised.is_none());
    assert_eq!(
        expired.reply,
        McpPortalReply::NotDispatched {
            operation_id: unanswered.operation,
            reason: McpNotDispatchedReason::Expired
        }
    );
    assert_eq!(
        approve(&world, &unanswered.approval, QUINN, deadline + 1).await,
        McpPersonReply::Refused {
            reason: McpPersonRefusal::AlreadyTerminal
        }
    );
    assert_eq!(
        world
            .store
            .count("SELECT count(*) FROM mcp_operations WHERE state_kind='armed'")
            .await,
        0
    );
}

#[tokio::test]
async fn approval_in_the_last_second_arms_once_on_the_first_poll_after_the_hour() {
    let world = org_world().await;
    let plane = world.plane();
    let session = world.session_caller();
    let started = start(&world, &session, "linear__create_issue", key(), 10).await;
    let call = pending(&started.reply);
    let hour = 10 + 60 * 60_000;
    let next_poll = at(hour + 1_000);
    assert!(
        matches!(started.reply, McpPortalReply::Pending { expires_at, .. } if expires_at > next_poll)
    );
    assert!(matches!(
        approve(&world, &call.approval, QUINN, hour - 1_000).await,
        McpPersonReply::Approval { .. }
    ));

    let first = plane
        .poll_decision(&call.operation, &call.token, next_poll)
        .await
        .unwrap();
    let replay = plane
        .poll_decision(&call.operation, &call.token, next_poll)
        .await
        .unwrap();

    assert!(
        matches!(first, McpPortalReply::Armed { dispatch } if dispatch.operation_id == call.operation)
    );
    assert_eq!(
        replay,
        McpPortalReply::Refused {
            reason: McpPortalRefusal::AlreadyConsumed
        }
    );
    assert_eq!(
        read_audit_outcomes(&world.store, &call.operation)
            .await
            .unwrap(),
        [
            McpAuditOutcome::Pending,
            McpAuditOutcome::Approved,
            McpAuditOutcome::Armed
        ]
    );
}

#[tokio::test]
async fn every_portal_reply_gives_the_same_deadline_before_and_after_the_yes() {
    let world = org_world().await;
    let plane = world.plane();
    let alice = world.person_caller(ALICE, W);
    let tool = "linear__create_issue";
    let minute = |n: i64| 10 + n * 60_000;
    let raised = start(&world, &alice, tool, None, minute(0)).await;
    let call = pending(&raised.reply);
    let row = read_tool_approval(&world.store, &call.approval)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.expires_at, at(minute(60)));
    assert_eq!(
        world
            .store
            .count(
                "SELECT occurrence_ms FROM engine_due_entries WHERE work_kind='mcp_tool_approval'"
            )
            .await,
        at(minute(60)).timestamp_millis()
    );

    let retry = start(&world, &alice, tool, None, minute(15)).await;
    assert!(retry.raised.is_none());
    let joined = pending(&retry.reply);
    let polled = plane
        .poll_decision(&joined.operation, &joined.token, at(minute(54)))
        .await
        .unwrap();
    assert!(matches!(
        approve(&world, &call.approval, QUINN, minute(55)).await,
        McpPersonReply::Approval { approval } if approval.expires_at == at(minute(60))
    ));
    let reconnect = start(&world, &alice, tool, None, minute(62)).await;
    assert!(reconnect.raised.is_none());

    for (stage, reply) in [
        ("raise", &raised.reply),
        ("pending rejoin", &retry.reply),
        ("pending poll", &polled),
        ("approved rejoin", &reconnect.reply),
    ] {
        let McpPortalReply::Pending {
            operation_id,
            approval_id,
            expires_at,
            ..
        } = reply
        else {
            panic!("{stage} did not return pending");
        };
        assert_eq!(operation_id, &call.operation, "{stage}");
        assert_eq!(approval_id, &call.approval, "{stage}");
        assert_eq!(*expires_at, at(minute(70)), "{stage}");
    }
    let resumed = pending(&reconnect.reply);
    let next = plane
        .poll_decision(&resumed.operation, &resumed.token, at(minute(62) + 1_000))
        .await
        .unwrap();
    assert!(
        matches!(next, McpPortalReply::Armed { dispatch } if dispatch.operation_id == call.operation)
    );
    assert_eq!(mcp_approvals(&world).await, 1);
}

// The tool runs inside the poll, so the caller must still listen after the last moment at which the call can start.
#[tokio::test]
async fn a_retry_late_in_an_early_answers_window_is_not_told_to_stop_before_the_hour() {
    let world = org_world().await;
    let plane = world.plane();
    let alice = world.person_caller(ALICE, W);
    let tool = "linear__create_issue";
    let minute = |n: i64| 10 + n * 60_000;
    let raised = start(&world, &alice, tool, None, minute(0)).await;
    let call = pending(&raised.reply);
    assert!(matches!(
        approve(&world, &call.approval, QUINN, minute(5)).await,
        McpPersonReply::Approval { .. }
    ));

    let retry = start(&world, &alice, tool, None, minute(14) + 40_000).await;
    assert!(retry.raised.is_none());
    assert!(matches!(
        retry.reply,
        McpPortalReply::Pending { expires_at, .. } if expires_at == at(minute(70))
    ));
    let joined = pending(&retry.reply);
    let reply = plane
        .poll_decision(&joined.operation, &joined.token, at(minute(15)))
        .await
        .unwrap();
    assert_eq!(
        reply,
        McpPortalReply::NotDispatched {
            operation_id: call.operation,
            reason: McpNotDispatchedReason::Expired
        }
    );
}

#[tokio::test]
async fn first_poll_after_the_unanswered_hour_closes_without_dispatch() {
    let world = org_world().await;
    let session = world.session_caller();
    let started = start(&world, &session, "linear__create_issue", key(), 10).await;
    let call = pending(&started.reply);
    let hour = 10 + 60 * 60_000;

    let reply = world
        .plane()
        .poll_decision(&call.operation, &call.token, at(hour + 1))
        .await
        .unwrap();

    assert_eq!(
        reply,
        McpPortalReply::NotDispatched {
            operation_id: call.operation.clone(),
            reason: McpNotDispatchedReason::Expired
        }
    );
    let expired = read_tool_approval(&world.store, &call.approval)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(expired.status, McpToolApprovalStatus::Expired);
    assert_eq!(expired.decided_at, Some(at(hour)));
    assert_eq!(
        approve(&world, &call.approval, QUINN, hour + 2).await,
        McpPersonReply::Refused {
            reason: McpPersonRefusal::AlreadyTerminal
        }
    );
    assert_eq!(
        read_audit_outcomes(&world.store, &call.operation)
            .await
            .unwrap(),
        [McpAuditOutcome::Pending, McpAuditOutcome::NotDispatched]
    );
    assert_eq!(
        world
            .store
            .count("SELECT count(*) FROM mcp_operations WHERE state_kind='armed'")
            .await,
        0
    );
}

/// F2: Alice's stock call waits (pending until its expiry; or approved and
/// unconsumed until its consume deadline). No sweep runs. One millisecond
/// before the deadline an identical retry joins it; at the deadline the retry
/// ends it (expired, its operation not dispatched) and opens a fresh call
/// with a fresh card. The ended approval is never reused.
#[tokio::test]
async fn a_stock_retry_past_an_unswept_pending_expiry_opens_a_fresh_call() {
    stock_retry_at_the_deadline(false).await;
}

#[tokio::test]
async fn a_stock_retry_past_an_unswept_consume_deadline_opens_a_fresh_call() {
    stock_retry_at_the_deadline(true).await;
}

async fn stock_retry_at_the_deadline(approved: bool) {
    let world = org_world().await;
    let alice = world.person_caller(ALICE, W);
    let first = pending(
        &start(&world, &alice, "linear__create_issue", None, 10)
            .await
            .reply,
    );
    let deadline = if approved {
        approve(&world, &first.approval, QUINN, 20).await;
        20 + MCP_APPROVAL_CONSUME_WINDOW_MS
    } else {
        10 + MCP_APPROVAL_PENDING_TTL_MS
    };
    let joined = start(&world, &alice, "linear__create_issue", None, deadline - 1).await;
    assert!(joined.raised.is_none());
    assert_eq!(pending(&joined.reply).approval, first.approval);
    let retry = start(&world, &alice, "linear__create_issue", None, deadline).await;
    assert!(retry.raised.is_some(), "a fresh card");
    let fresh = pending(&retry.reply);
    assert_ne!(fresh.approval, first.approval);
    assert_ne!(fresh.operation, first.operation);
    assert_eq!(
        read_tool_approval(&world.store, &first.approval)
            .await
            .unwrap()
            .unwrap()
            .status,
        McpToolApprovalStatus::Expired
    );
    assert_eq!(
        read_operation(&world.store, &first.operation)
            .await
            .unwrap()
            .unwrap()
            .status,
        McpOperationStatus::NotDispatched {
            reason: McpNotDispatchedReason::Expired
        }
    );
    assert_eq!(mcp_approvals(&world).await, 2);
    assert_eq!(
        world
            .store
            .count("SELECT count(*) FROM mcp_operations WHERE state_kind='armed'")
            .await,
        0,
        "the expired approval armed nothing"
    );
}

/// D13 / R5: a keyed retry past an unswept deadline answers as that one
/// operation ended, and raises nothing new.
#[tokio::test]
async fn a_keyed_retry_past_its_deadline_answers_not_dispatched() {
    let world = org_world().await;
    let session = world.session_caller();
    let first = pending(
        &start(&world, &session, "linear__create_issue", key(), 10)
            .await
            .reply,
    );
    let retry = start(
        &world,
        &session,
        "linear__create_issue",
        key(),
        10 + MCP_APPROVAL_PENDING_TTL_MS,
    )
    .await;
    assert!(retry.raised.is_none());
    assert_eq!(
        retry.reply,
        McpPortalReply::NotDispatched {
            operation_id: first.operation,
            reason: McpNotDispatchedReason::Expired
        }
    );
    assert_eq!(mcp_approvals(&world).await, 1);
}

/// R5 through `evaluate_and_start`: a key names one intent in one workspace.
/// Reused for another tool or another account it conflicts and changes
/// nothing; reused in another workspace it is that workspace's own operation
/// and never joins W's.
#[tokio::test]
async fn a_reused_key_conflicts_on_another_tool_or_account_and_never_crosses_workspaces() {
    let world = org_world().await;
    let connector: workspace_model::mcp_control_plane::McpConnectorId = world
        .store
        .text("SELECT connector_id FROM mcp_connector_catalog")
        .await
        .parse()
        .unwrap();
    let second_account = world
        .connect_as(&connector, AccountOwnership::OrgShared {}, QUINN, "second")
        .await;
    let second = world
        .attach_org(
            &connector,
            &second_account,
            "linear_b",
            AttachmentSubjectPolicy::AllMembersAndMachines,
        )
        .await;
    world
        .review(
            &second,
            QUINN,
            &[("create_issue", ToolRuleSetting::Inherit {})],
        )
        .await;
    let session = world.session_caller();
    let first = pending(
        &start(&world, &session, "linear__create_issue", key(), 10)
            .await
            .reply,
    );
    for (exposed, changed) in [
        ("linear__list", "tool"),
        ("linear_b__create_issue", "account"),
    ] {
        let reused = start(&world, &session, exposed, key(), 11).await;
        assert_eq!(
            reused.reply,
            McpPortalReply::Refused {
                reason: McpPortalRefusal::OperationConflict
            },
            "{changed}"
        );
        assert!(reused.raised.is_none(), "{changed}");
    }
    assert_eq!(
        world
            .store
            .count("SELECT count(*) FROM mcp_operations")
            .await,
        1,
        "a conflicting key opened nothing"
    );
    // Quinn manages W2 too; the same key there is W2's own operation.
    world.store.seed("INSERT INTO workspace_members(membership_id,workspace_id,person_id,role,state,membership_generation,added_via,added_by_person_id,removed_at,removed_by_person_id,created_at,updated_at) VALUES ('019f0000-0000-7000-8000-000000000e04','019f0000-0000-7000-8000-00000000000b','019f0000-0000-7000-8000-00000000b0b0','workspace_manager','active',1,'invite','019f0000-0000-7000-8000-0000000000b0',NULL,NULL,'2026-12-10T10:00:00.000Z','2026-12-10T10:00:00.000Z')").await;
    let account: workspace_model::mcp_control_plane::McpAccountId = world
        .store
        .text(&format!(
            "SELECT account_id FROM mcp_connected_accounts WHERE provider_subject='sub' AND connector_id='{connector}'"
        ))
        .await
        .parse()
        .unwrap();
    let in_w2 = world
        .attach_org_in(
            W2,
            QUINN,
            &connector,
            &account,
            "linear",
            AttachmentSubjectPolicy::AllMembersAndMachines,
        )
        .await;
    world
        .review(
            &in_w2,
            QUINN,
            &[("create_issue", ToolRuleSetting::Inherit {})],
        )
        .await;
    let quinn_w = world.person_caller(QUINN, W);
    let quinn_w2 = world.person_caller(QUINN, W2);
    let in_w = pending(
        &start(&world, &quinn_w, "linear__create_issue", key(), 12)
            .await
            .reply,
    );
    let elsewhere = pending(
        &start(&world, &quinn_w2, "linear__create_issue", key(), 13)
            .await
            .reply,
    );
    assert_ne!(elsewhere.operation, in_w.operation);
    assert_ne!(elsewhere.approval, in_w.approval);
    let joined = pending(
        &start(&world, &quinn_w, "linear__create_issue", key(), 14)
            .await
            .reply,
    );
    assert_eq!(
        joined.approval, in_w.approval,
        "W's key still names W's call"
    );
    assert_ne!(
        first.operation, in_w.operation,
        "principals never share a key"
    );
}

#[tokio::test]
async fn a_grant_at_minute_59_can_be_used_until_minute_69_exclusive() {
    for second in [3601, 3900, 4139, 4140] {
        let world = org_world().await;
        let session = world.session_caller();
        let started = start(&world, &session, "linear__create_issue", key(), 10).await;
        let call = pending(&started.reply);
        assert!(matches!(
            approve(&world, &call.approval, QUINN, 10 + 59 * 60_000).await,
            McpPersonReply::Approval { .. }
        ));
        let reply = world
            .plane()
            .poll_decision(&call.operation, &call.token, at(10 + second * 1000))
            .await
            .unwrap();
        if second == 4140 {
            assert_eq!(
                reply,
                McpPortalReply::NotDispatched {
                    operation_id: call.operation,
                    reason: McpNotDispatchedReason::Expired
                }
            );
        } else {
            assert!(
                matches!(reply,McpPortalReply::Armed{dispatch} if dispatch.operation_id==call.operation)
            );
        }
    }
}
