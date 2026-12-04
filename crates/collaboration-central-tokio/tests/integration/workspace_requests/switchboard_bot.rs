//! Dual-host V2 parity (Tokio): Switchboard bot single-home registration (`PiDurable` &
//! `OssHarness`, 0/2+ workspace refusals, nonexistent workspace, `ExternalWebhook`, non-person),
//! internal session isolation from `actor_machine_sessions`, 5-mutation replay + `RequestIdReused`,
//! store reopen persistence, runtime approval provenance (`origin_kind = 'switchboard_bot'`,
//! `workspace_id NOT NULL`, `machine_id = None`), and corrupt stored-row -> `StoreFailure::Corrupt`.
use super::support::*;
use super::workspace_collaboration::{create_named_workspace, person_caller};
use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, RowExpectation, SqlValue, Statement,
    StatementBatch, StoreFailure,
};
use collaboration_central_tokio::TokioWorkspaceHost;
use workspace_ids::{BotSessionId, RequestId, SessionRef, SwitchboardBotId, WorkspaceId};
use workspace_model::switchboard_bot_wire::{
    ApprovalOriginKind, BotApprovalState, BotHarnessSubmission, BotInternalSessionState,
    SwitchboardBotAnswer, SwitchboardBotCommand, SwitchboardBotHarnessKind,
    SwitchboardBotOperation, SwitchboardBotRefusal, SwitchboardBotResult, SwitchboardBotState,
};
use workspace_model::workspace_collaboration_wire::{CollaborationCaller, CollaborationPageLimit};
use workspace_model::{PostText, ResourceName};

fn post_text(raw: &str) -> PostText {
    raw.to_owned().try_into().unwrap()
}

fn bot_name(raw: &str) -> ResourceName {
    raw.to_owned().try_into().unwrap()
}

fn session_caller() -> CollaborationCaller {
    CollaborationCaller::Session {
        session: SessionRef {
            machine_id: id(2),
            session_id: "codex/non-person".parse().unwrap(),
        },
    }
}

#[tokio::test]
async fn switchboard_bot_registration_session_isolation_replay_and_reopen_parity() {
    let f = Fixture::new().await;
    let runtime = f.host.central(f.caller.organization_id()).await.unwrap();
    let ws1 = create_named_workspace(&f.host, &f.caller, 4001, "Bot Home W").await;
    let ws2 = create_named_workspace(&f.host, &f.caller, 4002, "Peer W2").await;
    let missing_ws: WorkspaceId = id(9999);
    let owner = person_caller(signed::OWNER);
    let read_machine_rows = async || {
        runtime.runtime().statement_host().read(Statement {
        sql: "SELECT central_session_id,agent_session_id FROM actor_machine_sessions ORDER BY central_session_id",
        args: vec![],
    }).await.unwrap()
    };
    let prior_machine_rows = read_machine_rows().await;
    assert!(
        !prior_machine_rows.rows.is_empty(),
        "the fixture has a real machine session"
    );
    let prior_public_sessions = f
        .host
        .list_registered_sessions_for_test(f.caller.organization_id())
        .await
        .unwrap();

    // 1. Non-person caller refused.
    let res = runtime
        .execute_switchboard_bot(SwitchboardBotCommand {
            caller: session_caller(),
            operation: SwitchboardBotOperation::RegisterBot {
                request_id: id(4100),
                home_workspaces: vec![ws1.clone()],
                display_name: bot_name("Denied Bot"),
                harness_kind: BotHarnessSubmission::PiDurable,
            },
        })
        .await
        .unwrap();
    assert_eq!(
        res,
        SwitchboardBotResult::Refused {
            refusal: SwitchboardBotRefusal::PersonCallerRequired {}
        }
    );

    // 2. ExternalWebhook refused.
    let res = runtime
        .execute_switchboard_bot(SwitchboardBotCommand {
            caller: owner.clone(),
            operation: SwitchboardBotOperation::RegisterBot {
                request_id: id(4101),
                home_workspaces: vec![ws1.clone()],
                display_name: bot_name("Webhook Bot"),
                harness_kind: BotHarnessSubmission::ExternalWebhook,
            },
        })
        .await
        .unwrap();
    assert_eq!(
        res,
        SwitchboardBotResult::Refused {
            refusal: SwitchboardBotRefusal::ExternalWebhookBotNotAllowed {}
        }
    );

    // 3. 0 workspaces refused.
    let res = runtime
        .execute_switchboard_bot(SwitchboardBotCommand {
            caller: owner.clone(),
            operation: SwitchboardBotOperation::RegisterBot {
                request_id: id(4102),
                home_workspaces: vec![],
                display_name: bot_name("Zero Home"),
                harness_kind: BotHarnessSubmission::PiDurable,
            },
        })
        .await
        .unwrap();
    assert_eq!(
        res,
        SwitchboardBotResult::Refused {
            refusal: SwitchboardBotRefusal::HomeWorkspaceRequired {}
        }
    );

    // 4. 2 workspaces refused.
    let res = runtime
        .execute_switchboard_bot(SwitchboardBotCommand {
            caller: owner.clone(),
            operation: SwitchboardBotOperation::RegisterBot {
                request_id: id(4103),
                home_workspaces: vec![ws1.clone(), ws2.clone()],
                display_name: bot_name("Multi Home"),
                harness_kind: BotHarnessSubmission::OssHarness,
            },
        })
        .await
        .unwrap();
    assert_eq!(
        res,
        SwitchboardBotResult::Refused {
            refusal: SwitchboardBotRefusal::MultipleHomeWorkspacesNotAllowed { count: 2 }
        }
    );

    // 5. Nonexistent workspace refused.
    let res = runtime
        .execute_switchboard_bot(SwitchboardBotCommand {
            caller: owner.clone(),
            operation: SwitchboardBotOperation::RegisterBot {
                request_id: id(4104),
                home_workspaces: vec![missing_ws.clone()],
                display_name: bot_name("Ghost Home"),
                harness_kind: BotHarnessSubmission::PiDurable,
            },
        })
        .await
        .unwrap();
    assert_eq!(
        res,
        SwitchboardBotResult::Refused {
            refusal: SwitchboardBotRefusal::WorkspaceNotFound {
                workspace_id: missing_ws
            }
        }
    );

    // 6. Both PiDurable and OssHarness succeed with single home workspace.
    let reg_req_1: RequestId = id(4110);
    let reg_op_1 = SwitchboardBotOperation::RegisterBot {
        request_id: reg_req_1.clone(),
        home_workspaces: vec![ws1.clone()],
        display_name: bot_name("Pi Bot"),
        harness_kind: BotHarnessSubmission::PiDurable,
    };
    let first_reg = runtime
        .execute_switchboard_bot(SwitchboardBotCommand {
            caller: owner.clone(),
            operation: reg_op_1.clone(),
        })
        .await
        .unwrap();
    let SwitchboardBotResult::Done {
        answer: SwitchboardBotAnswer::Registered { bot: bot1, .. },
    } = &first_reg
    else {
        panic!("expected Registered, got {first_reg:?}");
    };
    assert_eq!(bot1.harness_kind(), SwitchboardBotHarnessKind::PiDurable);
    assert_eq!(bot1.workspace_id(), &ws1);
    assert_eq!(bot1.state(), SwitchboardBotState::Active);
    let bot1_id = bot1.bot_id().clone();

    // Replay #1 (RegisterBot) + RequestIdReused
    assert_eq!(
        runtime
            .execute_switchboard_bot(SwitchboardBotCommand {
                caller: owner.clone(),
                operation: reg_op_1,
            })
            .await
            .unwrap(),
        first_reg
    );
    assert_eq!(
        runtime
            .execute_switchboard_bot(SwitchboardBotCommand {
                caller: owner.clone(),
                operation: SwitchboardBotOperation::RegisterBot {
                    request_id: reg_req_1,
                    home_workspaces: vec![ws2.clone()],
                    display_name: bot_name("Different"),
                    harness_kind: BotHarnessSubmission::OssHarness,
                },
            })
            .await
            .unwrap(),
        SwitchboardBotResult::Refused {
            refusal: SwitchboardBotRefusal::RequestIdReused {}
        }
    );

    let reg2 = runtime
        .execute_switchboard_bot(SwitchboardBotCommand {
            caller: owner.clone(),
            operation: SwitchboardBotOperation::RegisterBot {
                request_id: id(4111),
                home_workspaces: vec![ws2.clone()],
                display_name: bot_name("OSS Bot"),
                harness_kind: BotHarnessSubmission::OssHarness,
            },
        })
        .await
        .unwrap();
    let SwitchboardBotResult::Done {
        answer: SwitchboardBotAnswer::Registered { bot: bot2, .. },
    } = reg2
    else {
        panic!("expected Registered for OSS bot");
    };
    assert_eq!(bot2.harness_kind(), SwitchboardBotHarnessKind::OssHarness);
    let bot2_id = bot2.bot_id().clone();

    // 7. Start an internal session and keep the existing Mac session projection unchanged.
    let start_req: RequestId = id(4112);
    let start_op = SwitchboardBotOperation::StartInternalSession {
        request_id: start_req.clone(),
        bot_id: bot1_id.clone(),
    };
    let start_res = runtime
        .execute_switchboard_bot(SwitchboardBotCommand {
            caller: owner.clone(),
            operation: start_op.clone(),
        })
        .await
        .unwrap();
    let SwitchboardBotResult::Done {
        answer: SwitchboardBotAnswer::InternalSessionStarted { session: sess1, .. },
    } = &start_res
    else {
        panic!("expected InternalSessionStarted, got {start_res:?}");
    };
    assert_eq!(sess1.state(), BotInternalSessionState::Active);
    let sess1_id = sess1.bot_session_id().clone();

    // Replay #2 (StartInternalSession) + RequestIdReused
    assert_eq!(
        runtime
            .execute_switchboard_bot(SwitchboardBotCommand {
                caller: owner.clone(),
                operation: start_op,
            })
            .await
            .unwrap(),
        start_res
    );
    assert_eq!(
        runtime
            .execute_switchboard_bot(SwitchboardBotCommand {
                caller: owner.clone(),
                operation: SwitchboardBotOperation::StartInternalSession {
                    request_id: start_req,
                    bot_id: bot2_id.clone(),
                },
            })
            .await
            .unwrap(),
        SwitchboardBotResult::Refused {
            refusal: SwitchboardBotRefusal::RequestIdReused {}
        }
    );

    assert_eq!(read_machine_rows().await, prior_machine_rows);
    assert_eq!(
        f.host
            .list_registered_sessions_for_test(f.caller.organization_id())
            .await
            .unwrap(),
        prior_public_sessions
    );
    let actor_kinds = runtime
        .runtime()
        .statement_host()
        .read(Statement {
            sql: "SELECT actor_kind FROM actor_identities WHERE actor_id = ?1",
            args: vec![text(&bot1_id)],
        })
        .await
        .unwrap();
    assert_eq!(actor_kinds.rows, vec![vec![text("switchboard_bot")]]);

    // 8. Raise approval with owned active session + foreign session refusal + replay #3.
    let appr_req: RequestId = id(4113);
    let appr_op = SwitchboardBotOperation::RaiseBotApproval {
        request_id: appr_req.clone(),
        bot_id: bot1_id.clone(),
        bot_session_id: Some(sess1_id.clone()),
        summary: post_text("Deploy production service"),
    };
    let appr_res = runtime
        .execute_switchboard_bot(SwitchboardBotCommand {
            caller: owner.clone(),
            operation: appr_op.clone(),
        })
        .await
        .unwrap();
    let SwitchboardBotResult::Done {
        answer: SwitchboardBotAnswer::ApprovalRaised { approval, .. },
    } = &appr_res
    else {
        panic!("expected ApprovalRaised, got {appr_res:?}");
    };
    assert_eq!(approval.origin_kind(), ApprovalOriginKind::SwitchboardBot);
    assert_eq!(approval.workspace_id(), &ws1);
    assert_eq!(approval.machine_id(), None);
    assert_eq!(approval.state(), BotApprovalState::Waiting);
    assert_eq!(approval.bot_session_id(), Some(&sess1_id));

    // Replay #3 (RaiseBotApproval) + RequestIdReused
    assert_eq!(
        runtime
            .execute_switchboard_bot(SwitchboardBotCommand {
                caller: owner.clone(),
                operation: appr_op,
            })
            .await
            .unwrap(),
        appr_res
    );
    assert_eq!(
        runtime
            .execute_switchboard_bot(SwitchboardBotCommand {
                caller: owner.clone(),
                operation: SwitchboardBotOperation::RaiseBotApproval {
                    request_id: appr_req,
                    bot_id: bot1_id.clone(),
                    bot_session_id: None,
                    summary: post_text("Changed summary"),
                },
            })
            .await
            .unwrap(),
        SwitchboardBotResult::Refused {
            refusal: SwitchboardBotRefusal::RequestIdReused {}
        }
    );

    // Foreign bot cannot attach bot1's internal session.
    assert_eq!(
        runtime
            .execute_switchboard_bot(SwitchboardBotCommand {
                caller: owner.clone(),
                operation: SwitchboardBotOperation::RaiseBotApproval {
                    request_id: id(4114),
                    bot_id: bot2_id.clone(),
                    bot_session_id: Some(sess1_id.clone()),
                    summary: post_text("Hijack session"),
                },
            })
            .await
            .unwrap(),
        SwitchboardBotResult::Refused {
            refusal: SwitchboardBotRefusal::BotSessionNotOwnedByBot {
                bot_id: bot2_id.clone(),
                bot_session_id: sess1_id.clone(),
            }
        }
    );

    // 9. End internal session + replay #4 + RequestIdReused + refuse approval on ended session.
    let end_req: RequestId = id(4115);
    let end_op = SwitchboardBotOperation::EndInternalSession {
        request_id: end_req.clone(),
        bot_id: bot1_id.clone(),
        bot_session_id: sess1_id.clone(),
    };
    let end_res = runtime
        .execute_switchboard_bot(SwitchboardBotCommand {
            caller: owner.clone(),
            operation: end_op.clone(),
        })
        .await
        .unwrap();
    let SwitchboardBotResult::Done {
        answer:
            SwitchboardBotAnswer::InternalSessionEnded {
                session: ref ended_session,
                ..
            },
    } = end_res
    else {
        panic!("expected InternalSessionEnded, got {end_res:?}");
    };
    assert_eq!(ended_session.state(), BotInternalSessionState::Ended);
    let ended_session = (**ended_session).clone();
    assert_eq!(
        runtime
            .execute_switchboard_bot(SwitchboardBotCommand {
                caller: owner.clone(),
                operation: end_op,
            })
            .await
            .unwrap(),
        end_res
    );
    assert_eq!(
        runtime
            .execute_switchboard_bot(SwitchboardBotCommand {
                caller: owner.clone(),
                operation: SwitchboardBotOperation::EndInternalSession {
                    request_id: end_req,
                    bot_id: bot2_id.clone(),
                    bot_session_id: sess1_id.clone(),
                },
            })
            .await
            .unwrap(),
        SwitchboardBotResult::Refused {
            refusal: SwitchboardBotRefusal::RequestIdReused {}
        }
    );
    assert_eq!(
        runtime
            .execute_switchboard_bot(SwitchboardBotCommand {
                caller: owner.clone(),
                operation: SwitchboardBotOperation::RaiseBotApproval {
                    request_id: id(4116),
                    bot_id: bot1_id.clone(),
                    bot_session_id: Some(sess1_id.clone()),
                    summary: post_text("After ended"),
                },
            })
            .await
            .unwrap(),
        SwitchboardBotResult::Refused {
            refusal: SwitchboardBotRefusal::BotSessionNotActive {
                bot_session_id: sess1_id.clone(),
                state: BotInternalSessionState::Ended,
            }
        }
    );

    // 10. Revoke bot1 + replay #5 + RequestIdReused + refuse approval on revoked bot.
    let rev_req: RequestId = id(4117);
    let rev_op = SwitchboardBotOperation::RevokeBot {
        request_id: rev_req.clone(),
        bot_id: bot1_id.clone(),
    };
    let rev_res = runtime
        .execute_switchboard_bot(SwitchboardBotCommand {
            caller: owner.clone(),
            operation: rev_op.clone(),
        })
        .await
        .unwrap();
    assert!(matches!(
        rev_res,
        SwitchboardBotResult::Done {
            answer: SwitchboardBotAnswer::Revoked { ref bot, .. }
        } if bot.state() == SwitchboardBotState::Revoked
    ));
    assert_eq!(
        runtime
            .execute_switchboard_bot(SwitchboardBotCommand {
                caller: owner.clone(),
                operation: rev_op,
            })
            .await
            .unwrap(),
        rev_res
    );
    assert_eq!(
        runtime
            .execute_switchboard_bot(SwitchboardBotCommand {
                caller: owner.clone(),
                operation: SwitchboardBotOperation::RevokeBot {
                    request_id: rev_req,
                    bot_id: bot2_id.clone(),
                },
            })
            .await
            .unwrap(),
        SwitchboardBotResult::Refused {
            refusal: SwitchboardBotRefusal::RequestIdReused {}
        }
    );
    assert_eq!(
        runtime
            .execute_switchboard_bot(SwitchboardBotCommand {
                caller: owner.clone(),
                operation: SwitchboardBotOperation::RaiseBotApproval {
                    request_id: id(4118),
                    bot_id: bot1_id.clone(),
                    bot_session_id: None,
                    summary: post_text("After revoke"),
                },
            })
            .await
            .unwrap(),
        SwitchboardBotResult::Refused {
            refusal: SwitchboardBotRefusal::BotNotActive {
                bot_id: bot1_id.clone(),
                state: SwitchboardBotState::Revoked,
            }
        }
    );

    // 11. Reopen owning Tokio SQLite store and verify bots, sessions, and approval provenance persist.
    let root_path = f.root.path().to_path_buf();
    let clock = f.clock.clone();
    let org_id = f.caller.organization_id().clone();
    let keys_url = f.keys.url.clone();
    drop(runtime);
    f.host.close().await;

    let reopened = TokioWorkspaceHost::open_with_signin(&root_path, clock, settings(&keys_url))
        .await
        .unwrap();
    let runtime2 = reopened.central(&org_id).await.unwrap();
    let got = runtime2
        .execute_switchboard_bot(SwitchboardBotCommand {
            caller: owner.clone(),
            operation: SwitchboardBotOperation::GetBot {
                bot_id: bot1_id.clone(),
            },
        })
        .await
        .unwrap();
    assert!(matches!(
        got,
        SwitchboardBotResult::Done {
            answer: SwitchboardBotAnswer::Bot { ref bot }
        } if bot.state() == SwitchboardBotState::Revoked && bot.workspace_id() == &ws1
    ));
    let approvals = runtime2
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
    assert_eq!(approvals[0].workspace_id(), &ws1);
    assert_eq!(approvals[0].machine_id(), None);
    let listed_sessions = runtime2
        .execute_switchboard_bot(SwitchboardBotCommand {
            caller: owner.clone(),
            operation: SwitchboardBotOperation::ListInternalSessions {
                bot_id: bot1_id.clone(),
                limit: CollaborationPageLimit::default(),
                after_bot_session_id: None,
            },
        })
        .await
        .unwrap();
    let SwitchboardBotResult::Done {
        answer: SwitchboardBotAnswer::InternalSessionsListed { sessions, .. },
    } = listed_sessions
    else {
        panic!("expected InternalSessionsListed, got {listed_sessions:?}");
    };
    assert_eq!(sessions, vec![ended_session]);
    assert_eq!(
        reopened
            .list_registered_sessions_for_test(&org_id)
            .await
            .unwrap(),
        prior_public_sessions,
        "the Mac session list must stay unchanged after store reopen"
    );

    // 12. Corrupt stored rows -> StoreFailure::Corrupt across actor_kind, harness_kind, bot_state, origin_kind, machine_id!
    let exec_sql = |sql: &'static str, args: Vec<SqlValue>| {
        let rt = runtime2.clone();
        async move {
            let outcome = rt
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
        }
    };

    // Corrupt origin_kind on approval -> ListBotApprovals returns Corrupt
    exec_sql(
        "UPDATE switchboard_bot_approval_requests SET origin_kind = 'machine_session' WHERE bot_id = ?1",
        vec![text(&bot1_id)],
    )
    .await;
    assert!(matches!(
        runtime2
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
        "UPDATE switchboard_bot_approval_requests SET origin_kind = 'switchboard_bot', machine_id = ?2 WHERE bot_id = ?1",
        vec![text(&bot1_id), text(id::<workspace_ids::MachineId>(777))],
    )
    .await;
    assert!(matches!(
        runtime2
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
        vec![text(&bot2_id)],
    )
    .await;
    assert!(matches!(
        runtime2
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
        vec![text(&bot2_id)],
    )
    .await;
    exec_sql(
        "UPDATE actor_switchboard_bots SET harness_kind = 'external_webhook' WHERE bot_id = ?1",
        vec![text(&bot2_id)],
    )
    .await;
    assert!(matches!(
        runtime2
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
        vec![text(&bot2_id)],
    )
    .await;
    assert!(matches!(
        runtime2
            .execute_switchboard_bot(SwitchboardBotCommand {
                caller: owner,
                operation: SwitchboardBotOperation::GetBot { bot_id: bot2_id },
            })
            .await,
        Err(StoreFailure::Corrupt { .. })
    ));

    let _: BotSessionId = sess1_id;
    let _: SwitchboardBotId = bot1_id;
    reopened.close().await;
}
