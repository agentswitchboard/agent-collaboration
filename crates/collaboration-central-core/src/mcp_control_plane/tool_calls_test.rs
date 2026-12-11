//! V3 on real SQLite: envelope and stock coalescing, digest conflicts,
//! principal isolation, single-transaction consume + arm with one winner,
//! both crash cuts, stale admission and the session-liveness fence read
//! before the poll. The deadline sweeps are in `due_sweeps_test`; the commit
//! window's races are in `arming_race_test`.
use super::call_fixtures::{KEY, approve, org_world, pending};
use super::test_fixtures::{ALICE, at};
use central_link_protocol::mcp_control_plane_rpc::{
    McpPersonReply, McpPortalRefusal, McpPortalReply,
};
use central_storage::StoreFailure;
use serde_json::json;
use workspace_model::mcp_control_plane::McpAuditOutcome;

#[tokio::test]
async fn retries_coalesce_onto_one_approval_and_a_changed_intent_conflicts() {
    let world = org_world().await;
    let plane = world.plane();
    let session = world.session_caller();
    let key = Some(KEY.parse().unwrap());
    let first = plane
        .evaluate_and_start(
            &session,
            "linear__create_issue",
            json!({"title": "Bug"}),
            key.clone(),
            at(10),
        )
        .await
        .unwrap();
    assert!(first.raised.is_some());
    let first = pending(&first.reply);
    // Router retry with the same envelope key and the same intent.
    let again = plane
        .evaluate_and_start(
            &session,
            "linear__create_issue",
            json!({"title": "Bug"}),
            key.clone(),
            at(11),
        )
        .await
        .unwrap();
    assert!(again.raised.is_none());
    assert_eq!(pending(&again.reply).approval, first.approval);
    // One byte different on the same key: a conflict, never a second card.
    let altered = plane
        .evaluate_and_start(
            &session,
            "linear__create_issue",
            json!({"title": "Bum"}),
            key,
            at(12),
        )
        .await
        .unwrap();
    assert_eq!(
        altered.reply,
        McpPortalReply::Refused {
            reason: McpPortalRefusal::OperationConflict
        }
    );
    // A stock client coalesces only onto its own pending identical call.
    let alice = world.person_caller(ALICE, super::test_fixtures::W);
    let stock = pending(
        &plane
            .evaluate_and_start(
                &alice,
                "linear__create_issue",
                json!({"title": "Bug"}),
                None,
                at(13),
            )
            .await
            .unwrap()
            .reply,
    );
    assert_ne!(
        stock.approval, first.approval,
        "another principal never joins Alice's"
    );
    let stock_again = pending(
        &plane
            .evaluate_and_start(
                &alice,
                "linear__create_issue",
                json!({"title": "Bug"}),
                None,
                at(14),
            )
            .await
            .unwrap()
            .reply,
    );
    assert_eq!(stock_again.approval, stock.approval);
    assert_eq!(
        world
            .store
            .count("SELECT count(*) FROM durable_action_approvals WHERE kind='mcp_tool_call'")
            .await,
        2
    );
    // The rotated poll token replaces the old one for that operation.
    assert_eq!(
        plane
            .poll_decision(&stock.operation, &stock.token, at(15))
            .await
            .unwrap(),
        McpPortalReply::Refused {
            reason: McpPortalRefusal::WrongToken
        }
    );
}

#[tokio::test]
async fn an_approval_arms_exactly_once_and_a_replay_is_already_consumed() {
    let world = org_world().await;
    let plane = world.plane();
    let call = pending(
        &plane
            .evaluate_and_start(
                &world.session_caller(),
                "linear__create_issue",
                json!({"title": "Bug"}),
                None,
                at(10),
            )
            .await
            .unwrap()
            .reply,
    );
    assert!(matches!(
        plane
            .poll_decision(&call.operation, &call.token, at(11))
            .await
            .unwrap(),
        McpPortalReply::Pending { .. }
    ));
    assert!(matches!(
        approve(&world, &call.approval, ALICE, 20).await,
        McpPersonReply::Approval { .. }
    ));
    // A replayed poll after the winner armed: AlreadyConsumed. The truly
    // interleaved race is `arming_race_test`.
    let winner = plane
        .poll_decision(&call.operation, &call.token, at(21))
        .await
        .unwrap();
    let loser = plane
        .poll_decision(&call.operation, &call.token, at(21))
        .await
        .unwrap();
    let McpPortalReply::Armed { dispatch } = winner else {
        panic!("{winner:?}")
    };
    assert_eq!(dispatch.armed_deadline, at(21 + 60_000));
    assert_eq!(
        loser,
        McpPortalReply::Refused {
            reason: McpPortalRefusal::AlreadyConsumed
        }
    );
    assert_eq!(
        super::operation_rows::read_audit_outcomes(&world.store, &call.operation)
            .await
            .unwrap(),
        [
            McpAuditOutcome::Pending,
            McpAuditOutcome::Approved,
            McpAuditOutcome::Armed
        ]
    );
    assert_eq!(
        world
            .store
            .count("SELECT count(*) FROM mcp_operations WHERE state_kind='armed'")
            .await,
        1
    );
    // The approval never touched the standing rule.
    assert_eq!(
        world.store.count("SELECT count(*) FROM workspace_tool_rules WHERE explicit_mode IS NULL AND tool_name='create_issue'").await,
        1
    );
    assert_eq!(
        world
            .store
            .count("SELECT count(*) FROM engine_due_entries WHERE work_kind='mcp_operation'")
            .await,
        1
    );
}

/// V3 crash cuts: a failure before the consume + arm commit strands nothing;
/// a reply lost after it leaves exactly one armed dispatch.
#[tokio::test]
async fn crash_cuts_never_strand_or_double_arm() {
    let world = org_world().await;
    let plane = world.plane();
    let call = pending(
        &plane
            .evaluate_and_start(
                &world.session_caller(),
                "linear__create_issue",
                json!({"title": "Bug"}),
                None,
                at(10),
            )
            .await
            .unwrap()
            .reply,
    );
    approve(&world, &call.approval, ALICE, 20).await;
    world.store.fail_next_before_commit();
    assert_eq!(
        plane
            .poll_decision(&call.operation, &call.token, at(21))
            .await,
        Err(StoreFailure::Unavailable)
    );
    assert_eq!(
        world
            .store
            .count("SELECT count(*) FROM mcp_tool_approval_details WHERE consumed_at IS NOT NULL")
            .await,
        0
    );
    assert_eq!(
        world
            .store
            .count("SELECT count(*) FROM mcp_operations WHERE state_kind='pending'")
            .await,
        1
    );
    world.store.lose_next_answer_after_commit();
    assert_eq!(
        plane
            .poll_decision(&call.operation, &call.token, at(22))
            .await,
        Err(StoreFailure::AnswerLost)
    );
    assert_eq!(
        plane
            .poll_decision(&call.operation, &call.token, at(23))
            .await
            .unwrap(),
        McpPortalReply::Refused {
            reason: McpPortalRefusal::AlreadyConsumed
        }
    );
    assert_eq!(
        world
            .store
            .count("SELECT count(*) FROM mcp_operations WHERE state_kind='armed'")
            .await,
        1
    );
}

/// R4 / V2: the session ended (or its allowance was withdrawn) after the human
/// approved: arming is refused with zero dispatch. A moved policy revision
/// refuses it too, while a background token refresh does not.
#[tokio::test]
async fn the_liveness_fence_and_admission_revisions_refuse_a_stale_arm() {
    for stale in [
        "UPDATE actor_machine_sessions SET session_state='ended'",
        "UPDATE login_machine_allowances SET state='withdrawn'",
        "UPDATE workspace_mcp_attachments SET workspace_policy_revision=workspace_policy_revision+1",
        "UPDATE mcp_connected_accounts SET account_generation=account_generation+1",
    ] {
        let world = org_world().await;
        let plane = world.plane();
        let call = pending(
            &plane
                .evaluate_and_start(
                    &world.session_caller(),
                    "linear__create_issue",
                    json!({"n": 1}),
                    None,
                    at(10),
                )
                .await
                .unwrap()
                .reply,
        );
        approve(&world, &call.approval, ALICE, 20).await;
        world.store.seed(stale).await;
        assert_eq!(
            plane
                .poll_decision(&call.operation, &call.token, at(21))
                .await
                .unwrap(),
            McpPortalReply::Refused {
                reason: McpPortalRefusal::StaleAdmission
            },
            "{stale}"
        );
        assert_eq!(
            world
                .store
                .count("SELECT count(*) FROM mcp_operations WHERE state_kind='armed'")
                .await,
            0,
            "{stale}"
        );
    }
    // A health projection (Vault's refresh) keeps the generation: still arms.
    let world = org_world().await;
    let plane = world.plane();
    let call = pending(
        &plane
            .evaluate_and_start(
                &world.session_caller(),
                "linear__create_issue",
                json!({"n": 2}),
                None,
                at(10),
            )
            .await
            .unwrap()
            .reply,
    );
    approve(&world, &call.approval, ALICE, 20).await;
    let account: workspace_model::mcp_control_plane::McpAccountId = world
        .store
        .text("SELECT account_id FROM mcp_connected_accounts")
        .await
        .parse()
        .unwrap();
    for health in [
        workspace_model::mcp_control_plane::AccountCredentialState::Degraded,
        workspace_model::mcp_control_plane::AccountCredentialState::Active,
    ] {
        assert!(matches!(
            plane
                .project_credential_health(&account, 1, health, at(20))
                .await
                .unwrap(),
            McpPortalReply::CredentialHealthProjected { .. }
        ));
    }
    assert!(matches!(
        plane
            .poll_decision(&call.operation, &call.token, at(21))
            .await
            .unwrap(),
        McpPortalReply::Armed { .. }
    ));
}
