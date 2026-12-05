//! Owning-store provenance and corruption checks after the bot journey reopens Central.
use super::super::support::{id, text};
use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, RowExpectation, SqlValue, Statement,
    StatementBatch, StoreFailure,
};
use collaboration_central_core::WorkspaceRuntime;
use collaboration_central_tokio::{ObjectStorage, TokioWorkspaceStores};
use workspace_ids::{ApprovalRequestId, BotSessionId, WorkspaceBotId, WorkspaceId};
use workspace_model::workspace_bot_wire::{
    ApprovalOriginKind, WorkspaceBotAnswer, WorkspaceBotCommand, WorkspaceBotOperation,
    WorkspaceBotResult,
};
use workspace_model::workspace_collaboration_wire::{CollaborationCaller, CollaborationPageLimit};

pub(super) async fn assert_reopened_bot_approval(
    runtime: &WorkspaceRuntime<ObjectStorage, TokioWorkspaceStores>,
    owner: &CollaborationCaller,
    bot1_id: &WorkspaceBotId,
    sess1_id: &BotSessionId,
    ws1: &WorkspaceId,
    approval_id: &ApprovalRequestId,
) {
    let approvals = runtime
        .execute_workspace_bot(WorkspaceBotCommand {
            caller: owner.clone(),
            operation: WorkspaceBotOperation::ListBotApprovals {
                bot_id: Some(bot1_id.clone()),
                workspace_id: Some(ws1.clone()),
                limit: CollaborationPageLimit::default(),
                after_approval_request_id: None,
            },
        })
        .await
        .unwrap();
    let WorkspaceBotResult::Done {
        answer: WorkspaceBotAnswer::ApprovalsListed { approvals, .. },
    } = approvals
    else {
        panic!("expected ApprovalsListed");
    };
    assert_eq!(approvals.len(), 1);
    assert_eq!(approvals[0].origin_kind(), ApprovalOriginKind::WorkspaceBot);
    assert_eq!(approvals[0].workspace_id(), ws1);
    assert_eq!(approvals[0].machine_id(), None);
    assert_eq!(approvals[0].approval_request_id(), approval_id);
    assert_eq!(approvals[0].bot_id(), bot1_id);
    assert_eq!(approvals[0].bot_session_id(), Some(sess1_id));

    let provenance = runtime
        .runtime()
        .statement_host()
        .read(Statement {
            sql: "SELECT approval.approval_row_id, approval.workspace_id, approval.origin_kind, approval.machine_id, bot.bot_id, bot.bot_session_id
                  FROM approval_requests approval
                  LEFT JOIN workspace_bot_approval_requests bot ON bot.approval_request_id = approval.approval_row_id
                  WHERE approval.approval_row_id = ?1",
            args: vec![text(approval_id)],
        })
        .await
        .unwrap();
    assert_eq!(
        provenance.rows,
        vec![vec![
            text(approval_id),
            text(ws1),
            text("workspace_bot"),
            SqlValue::Null,
            text(bot1_id),
            text(sess1_id),
        ]],
        "the owning store retains one canonical approval keyed by captured approval ID after replay, refusal, and reopen",
    );

    let actor_linkage = runtime
        .runtime()
        .statement_host()
        .read(Statement {
            sql: "SELECT ai.actor_id, ai.actor_kind, b.bot_id, b.workspace_id, s.bot_session_id, s.bot_id, s.workspace_id
                  FROM actor_identities ai
                  JOIN actor_workspace_bots b ON b.bot_id = ai.actor_id
                  JOIN workspace_bot_internal_sessions s ON s.bot_id = b.bot_id
                  WHERE ai.actor_id = ?1",
            args: vec![text(bot1_id)],
        })
        .await
        .unwrap();
    assert_eq!(
        actor_linkage.rows,
        vec![vec![
            text(bot1_id),
            text("workspace_bot"),
            text(bot1_id),
            text(ws1),
            text(sess1_id),
            text(bot1_id),
            text(ws1),
        ]],
        "reopened owning store retains exact workspace_bot actor_kind and bot/home/session linkage",
    );
}

pub(super) async fn assert_bot_corruption_is_rejected(
    runtime: &WorkspaceRuntime<ObjectStorage, TokioWorkspaceStores>,
    owner: &CollaborationCaller,
    bot1_id: &WorkspaceBotId,
    bot2_id: &WorkspaceBotId,
    approval_id: &ApprovalRequestId,
) {
    let exec_sql = |sql: &'static str, args: Vec<SqlValue>| async move {
        let outcome = runtime
            .runtime()
            .statement_host()
            .run_batch(StatementBatch {
                statements: vec![GuardedStatement {
                    statement: Statement { sql, args },
                    expect: RowExpectation::Exactly(1),
                }],
                alarm: AlarmUpdate::Unchanged,
            })
            .await
            .unwrap();
        assert!(matches!(outcome, BatchOutcome::Applied { .. }));
    };

    // Corrupt origin_kind (machine_session and retired switchboard_bot) -> ListBotApprovals returns Corrupt
    for bad_origin in ["machine_session", "switchboard_bot"] {
        exec_sql(
            "UPDATE approval_requests SET origin_kind = ?2 WHERE approval_row_id = ?1",
            vec![text(approval_id), text(bad_origin)],
        )
        .await;
        assert!(matches!(
            runtime
                .execute_workspace_bot(WorkspaceBotCommand {
                    caller: owner.clone(),
                    operation: WorkspaceBotOperation::ListBotApprovals {
                        bot_id: Some(bot1_id.clone()),
                        workspace_id: None,
                        limit: CollaborationPageLimit::default(),
                        after_approval_request_id: None,
                    },
                })
                .await,
            Err(StoreFailure::Corrupt { .. })
        ));
    }

    // Restore origin_kind, corrupt non-null machine_id -> Corrupt
    exec_sql(
        "UPDATE approval_requests SET origin_kind = 'workspace_bot', machine_id = ?2 WHERE approval_row_id = ?1",
        vec![text(approval_id), text(id::<workspace_ids::MachineId>(777))],
    )
    .await;
    assert!(matches!(
        runtime
            .execute_workspace_bot(WorkspaceBotCommand {
                caller: owner.clone(),
                operation: WorkspaceBotOperation::ListBotApprovals {
                    bot_id: Some(bot1_id.clone()),
                    workspace_id: None,
                    limit: CollaborationPageLimit::default(),
                    after_approval_request_id: None,
                },
            })
            .await,
        Err(StoreFailure::Corrupt { .. })
    ));

    // Corrupt actor_kind (agent_session and retired switchboard_bot) -> GetBot returns Corrupt
    for bad_actor_kind in ["agent_session", "switchboard_bot"] {
        exec_sql(
            "UPDATE actor_identities SET actor_kind = ?2 WHERE actor_id = ?1",
            vec![text(bot2_id), text(bad_actor_kind)],
        )
        .await;
        assert!(matches!(
            runtime
                .execute_workspace_bot(WorkspaceBotCommand {
                    caller: owner.clone(),
                    operation: WorkspaceBotOperation::GetBot {
                        bot_id: bot2_id.clone(),
                    },
                })
                .await,
            Err(StoreFailure::Corrupt { .. })
        ));
    }

    // Restore actor_kind, corrupt harness_kind -> GetBot returns Corrupt
    exec_sql(
        "UPDATE actor_identities SET actor_kind = 'workspace_bot' WHERE actor_id = ?1",
        vec![text(bot2_id)],
    )
    .await;
    exec_sql(
        "UPDATE actor_workspace_bots SET harness_kind = 'external_webhook' WHERE bot_id = ?1",
        vec![text(bot2_id)],
    )
    .await;
    assert!(matches!(
        runtime
            .execute_workspace_bot(WorkspaceBotCommand {
                caller: owner.clone(),
                operation: WorkspaceBotOperation::GetBot {
                    bot_id: bot2_id.clone(),
                },
            })
            .await,
        Err(StoreFailure::Corrupt { .. })
    ));

    // Restore harness_kind, corrupt bot_state -> GetBot returns Corrupt
    exec_sql(
        "UPDATE actor_workspace_bots SET harness_kind = 'oss_harness', bot_state = 'broken' WHERE bot_id = ?1",
        vec![text(bot2_id)],
    )
    .await;
    assert!(matches!(
        runtime
            .execute_workspace_bot(WorkspaceBotCommand {
                caller: owner.clone(),
                operation: WorkspaceBotOperation::GetBot {
                    bot_id: bot2_id.clone()
                },
            })
            .await,
        Err(StoreFailure::Corrupt { .. })
    ));
}
