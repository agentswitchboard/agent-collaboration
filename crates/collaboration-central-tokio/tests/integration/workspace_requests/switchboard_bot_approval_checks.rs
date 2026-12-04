//! Owning-store provenance and corruption checks after the bot journey reopens Central.
use super::super::support::{id, text};
use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, RowExpectation, SqlValue, Statement,
    StatementBatch, StoreFailure,
};
use collaboration_central_core::WorkspaceRuntime;
use collaboration_central_tokio::{ObjectStorage, TokioWorkspaceStores};
use workspace_ids::{ApprovalRequestId, SwitchboardBotId, WorkspaceId};
use workspace_model::switchboard_bot_wire::{
    ApprovalOriginKind, SwitchboardBotAnswer, SwitchboardBotCommand, SwitchboardBotOperation,
    SwitchboardBotResult,
};
use workspace_model::workspace_collaboration_wire::{CollaborationCaller, CollaborationPageLimit};

pub(super) async fn assert_reopened_bot_approval(
    runtime: &WorkspaceRuntime<ObjectStorage, TokioWorkspaceStores>,
    owner: &CollaborationCaller,
    bot1_id: &SwitchboardBotId,
    ws1: &WorkspaceId,
    approval_id: &ApprovalRequestId,
) {
    let approvals = runtime
        .execute_switchboard_bot(SwitchboardBotCommand {
            caller: owner.clone(),
            operation: SwitchboardBotOperation::ListBotApprovals {
                bot_id: Some(bot1_id.clone()),
                workspace_id: Some(ws1.clone()),
                limit: CollaborationPageLimit::default(),
                after_approval_request_id: None,
            },
        })
        .await
        .unwrap();
    let SwitchboardBotResult::Done {
        answer: SwitchboardBotAnswer::ApprovalsListed { approvals, .. },
    } = approvals
    else {
        panic!("expected ApprovalsListed");
    };
    assert_eq!(approvals.len(), 1);
    assert_eq!(
        approvals[0].origin_kind(),
        ApprovalOriginKind::SwitchboardBot
    );
    assert_eq!(approvals[0].workspace_id(), ws1);
    assert_eq!(approvals[0].machine_id(), None);
    assert_eq!(approvals[0].approval_request_id(), approval_id);
    let provenance = runtime.runtime().statement_host().read(Statement {
        sql: "SELECT approval.approval_row_id, approval.workspace_id, approval.origin_kind, approval.machine_id, bot.bot_id
              FROM approval_requests approval
              LEFT JOIN switchboard_bot_approval_requests bot ON bot.approval_request_id = approval.approval_row_id
              WHERE approval.origin_kind = 'switchboard_bot' ORDER BY approval.approval_row_id",
        args: vec![],
    }).await.unwrap();
    assert_eq!(
        provenance.rows,
        vec![vec![
            text(approval_id),
            text(ws1),
            text("switchboard_bot"),
            SqlValue::Null,
            text(bot1_id),
        ]],
        "the owning store retains one canonical approval after replay, refusal, and reopen",
    );
}

pub(super) async fn assert_bot_corruption_is_rejected(
    runtime: &WorkspaceRuntime<ObjectStorage, TokioWorkspaceStores>,
    owner: &CollaborationCaller,
    bot1_id: &SwitchboardBotId,
    bot2_id: &SwitchboardBotId,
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

    // Corrupt origin_kind on approval -> ListBotApprovals returns Corrupt
    exec_sql(
        "UPDATE approval_requests SET origin_kind = 'machine_session' WHERE approval_row_id = ?1",
        vec![text(approval_id)],
    )
    .await;
    assert!(matches!(
        runtime
            .execute_switchboard_bot(SwitchboardBotCommand {
                caller: owner.clone(),
                operation: SwitchboardBotOperation::ListBotApprovals {
                    bot_id: Some(bot1_id.clone()),
                    workspace_id: None,
                    limit: CollaborationPageLimit::default(),
                    after_approval_request_id: None,
                },
            })
            .await,
        Err(StoreFailure::Corrupt { .. })
    ));

    // Restore origin_kind, corrupt non-null machine_id -> Corrupt
    exec_sql(
        "UPDATE approval_requests SET origin_kind = 'switchboard_bot', machine_id = ?2 WHERE approval_row_id = ?1",
        vec![text(approval_id), text(id::<workspace_ids::MachineId>(777))],
    )
    .await;
    assert!(matches!(
        runtime
            .execute_switchboard_bot(SwitchboardBotCommand {
                caller: owner.clone(),
                operation: SwitchboardBotOperation::ListBotApprovals {
                    bot_id: Some(bot1_id.clone()),
                    workspace_id: None,
                    limit: CollaborationPageLimit::default(),
                    after_approval_request_id: None,
                },
            })
            .await,
        Err(StoreFailure::Corrupt { .. })
    ));

    // Corrupt actor_kind -> GetBot returns Corrupt
    exec_sql(
        "UPDATE actor_identities SET actor_kind = 'agent_session' WHERE actor_id = ?1",
        vec![text(bot2_id)],
    )
    .await;
    assert!(matches!(
        runtime
            .execute_switchboard_bot(SwitchboardBotCommand {
                caller: owner.clone(),
                operation: SwitchboardBotOperation::GetBot {
                    bot_id: bot2_id.clone(),
                },
            })
            .await,
        Err(StoreFailure::Corrupt { .. })
    ));

    // Restore actor_kind, corrupt harness_kind -> GetBot returns Corrupt
    exec_sql(
        "UPDATE actor_identities SET actor_kind = 'switchboard_bot' WHERE actor_id = ?1",
        vec![text(bot2_id)],
    )
    .await;
    exec_sql(
        "UPDATE actor_switchboard_bots SET harness_kind = 'external_webhook' WHERE bot_id = ?1",
        vec![text(bot2_id)],
    )
    .await;
    assert!(matches!(
        runtime
            .execute_switchboard_bot(SwitchboardBotCommand {
                caller: owner.clone(),
                operation: SwitchboardBotOperation::GetBot {
                    bot_id: bot2_id.clone(),
                },
            })
            .await,
        Err(StoreFailure::Corrupt { .. })
    ));

    // Restore harness_kind, corrupt bot_state -> GetBot returns Corrupt
    exec_sql(
        "UPDATE actor_switchboard_bots SET harness_kind = 'oss_harness', bot_state = 'broken' WHERE bot_id = ?1",
        vec![text(bot2_id)],
    )
    .await;
    assert!(matches!(
        runtime
            .execute_switchboard_bot(SwitchboardBotCommand {
                caller: owner.clone(),
                operation: SwitchboardBotOperation::GetBot {
                    bot_id: bot2_id.clone()
                },
            })
            .await,
        Err(StoreFailure::Corrupt { .. })
    ));
}
