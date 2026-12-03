//! Dual-host V2 parity (Tokio): Switchboard bot shared workspace boundary and bilateral
//! `W <-> W2` three-checkpoint enforcement using production CP1 (`send_direct_message_from_switchboard_bot`
//! with live recipient machine workspace allowance), CP2 (including invited-while-`Proposed` bilateral
//! guard), and ordinary production CP3 (`windowed_welcome_page` + `prepare_windowed_delivery`)
//! across bot revocation, recipient allowance withdrawal, and bilateral revocation.
use super::support::*;
use super::workspace_collaboration::{
    SessionSeed, create_named_workspace, person_caller, seed_allowance_and_session,
    set_allowance_state,
};
use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, RowExpectation, Statement, StatementBatch,
};
use fleet_contracts::mail_link::{WelcomeDeliveryPage, WindowedDeliveryDecision};
use router_clock::RuntimeClock;
use workspace_ids::{
    MachineId, MessageId, ProjectId, SessionRef, SwitchboardBotId, ThreadId, WorkLogEntryId,
    WorkspaceId,
};
use workspace_model as m;
use workspace_model::central_mail::{
    CentralMailAnswer, CentralMailOperation, CentralMailRefusal, CentralMailRequest,
    CentralMailResult, MessageDelivery,
};
use workspace_model::switchboard_bot_wire::{
    BotHarnessSubmission, SwitchboardBotAnswer, SwitchboardBotCommand, SwitchboardBotOperation,
    SwitchboardBotResult,
};
use workspace_model::workspace_collaboration_wire::{
    WorkspaceCollaborationAnswer, WorkspaceCollaborationCommand, WorkspaceCollaborationOperation,
    WorkspaceCollaborationResult,
};

#[tokio::test]
async fn switchboard_bot_obeys_home_and_bilateral_three_checkpoint_boundaries_with_immediate_stop()
{
    let f = Fixture::new().await;
    let org = f.caller.organization_id().clone();
    let runtime = f.host.central(&org).await.unwrap();
    let owner = person_caller(signed::OWNER);
    let now_s = f.clock.utc_now().timestamp();

    let ws_home = create_named_workspace(&f.host, &f.caller, 5001, "Bot Home W").await;
    let ws_peer = f.workspace.clone();

    // Seed registered machine sessions in BOTH ws_home and ws_peer so production CP1 and CP3
    // always exercise live recipient home workspace + live `login_machine_allowances`.
    let machine_home: MachineId = id(5190);
    let enrollment_home = id::<WorkspaceId>(5191).to_string();
    seed_machine_for(&f.host, &org, &machine_home, 5191, now_s).await;
    let sess_home_name = "home-bot-cp1-sess";
    seed_allowance_and_session(
        &f.host,
        SessionSeed {
            organization: &org,
            machine_id: &machine_home,
            enrollment_id: &enrollment_home,
            session_id: sess_home_name,
            workspace_id: &ws_home,
            allowance_id_num: 5192,
            central_session_num: 5195,
            now: now_s,
        },
    )
    .await;
    let sess_home = SessionRef {
        machine_id: machine_home.clone(),
        session_id: sess_home_name.parse().unwrap(),
    };

    let machine_peer: MachineId = id(5200);
    let enrollment_peer = id::<WorkspaceId>(5201).to_string();
    seed_machine_for(&f.host, &org, &machine_peer, 5201, now_s).await;
    let sess_peer_name = "peer-bot-cp3-sess";
    seed_allowance_and_session(
        &f.host,
        SessionSeed {
            organization: &org,
            machine_id: &machine_peer,
            enrollment_id: &enrollment_peer,
            session_id: sess_peer_name,
            workspace_id: &ws_peer,
            allowance_id_num: 5210,
            central_session_num: 5220,
            now: now_s,
        },
    )
    .await;
    let sess_peer = SessionRef {
        machine_id: machine_peer.clone(),
        session_id: sess_peer_name.parse().unwrap(),
    };
    let caller_peer = authenticated(
        &f.host,
        m::Caller::Session(sess_peer.clone()),
        &enrollment_peer,
        now_s,
    )
    .await;
    let peer_attachment = caller_peer.connection().attachment();

    let send_from_bot = |req_num: u32, bot: &SwitchboardBotId, to: &SessionRef, body_text: &str| {
        let rt = runtime.clone();
        let bot = bot.clone();
        let to = to.clone();
        let body_text = body_text.to_owned();
        let sent_at = f.clock.utc_now();
        async move {
            rt.send_direct_message_from_switchboard_bot(
                &bot,
                CentralMailRequest {
                    request_id: id(req_num),
                    operation: CentralMailOperation::SendMessage {
                        to,
                        body: body_text.try_into().unwrap(),
                        delivery: MessageDelivery::Auto,
                        reply_to: None,
                        sent_at,
                    },
                },
            )
            .await
            .unwrap()
        }
    };

    // Create an area and two real threads inside ws_peer.
    let area_peer = match created(
        call(
            &f.host,
            &f.caller,
            Some(ws_peer.clone()),
            5003,
            m::WorkspaceOperation::CreateArea {
                name: name("Peer Area"),
                description: "Peer area".to_owned().try_into().unwrap(),
            },
        )
        .await,
    ) {
        m::ItemRef::Area(aid) => aid,
        other => panic!("expected area, got {other:?}"),
    };
    let shared_thread_id: ThreadId = match created(
        call(
            &f.host,
            &f.caller,
            Some(ws_peer.clone()),
            5004,
            m::WorkspaceOperation::CreateThread {
                area_id: area_peer.clone(),
                title: name("Shared Thread"),
                body: "Hello peer".to_owned().try_into().unwrap(),
                addressees: vec![],
            },
        )
        .await,
    ) {
        m::ItemRef::Thread(tid) => tid,
        other => panic!("expected thread, got {other:?}"),
    };
    let uninvited_thread_id: ThreadId = match created(
        call(
            &f.host,
            &f.caller,
            Some(ws_peer.clone()),
            5005,
            m::WorkspaceOperation::CreateThread {
                area_id: area_peer,
                title: name("Private Thread"),
                body: "Private".to_owned().try_into().unwrap(),
                addressees: vec![],
            },
        )
        .await,
    ) {
        m::ItemRef::Thread(tid) => tid,
        other => panic!("expected thread, got {other:?}"),
    };
    let private_project = m::ItemRef::Project(id::<ProjectId>(5090));
    let private_worklog = m::ItemRef::WorkLogEntry(id::<WorkLogEntryId>(5091));
    let shared_thread_ref = m::ItemRef::Thread(shared_thread_id.clone());
    let uninvited_thread_ref = m::ItemRef::Thread(uninvited_thread_id.clone());

    let reg_bot = |req_num: u32, label: &str| {
        let rt = runtime.clone();
        let owner = owner.clone();
        let home = ws_home.clone();
        let label = label.to_owned();
        async move {
            let res = rt
                .execute_switchboard_bot(SwitchboardBotCommand {
                    caller: owner,
                    operation: SwitchboardBotOperation::RegisterBot {
                        request_id: id(req_num),
                        home_workspaces: vec![home],
                        display_name: label.try_into().unwrap(),
                        harness_kind: BotHarnessSubmission::PiDurable,
                    },
                })
                .await
                .unwrap();
            let SwitchboardBotResult::Done {
                answer: SwitchboardBotAnswer::Registered { bot, .. },
            } = res
            else {
                panic!("register failed: {res:?}");
            };
            bot.bot_id().clone()
        }
    };
    let bot_bilat = reg_bot(5010, "Bot Bilat").await;
    let bot_self = reg_bot(5011, "Bot Self").await;

    // 1. Home workspace W succeeds across access + production CP1 + CP2 + CP3 while Active.
    assert!(
        runtime
            .admit_switchboard_bot_workspace_access(&bot_bilat, &ws_home)
            .await
            .unwrap()
    );
    assert!(matches!(
        send_from_bot(5030, &bot_bilat, &sess_home, "Home DM").await,
        CentralMailResult::Done(CentralMailAnswer::Queued { .. })
    ));
    assert!(
        runtime
            .admit_switchboard_bot_notice_fanout(&ws_home, &bot_bilat, None, &private_project)
            .await
            .unwrap()
    );
    assert!(
        runtime
            .admit_switchboard_bot_mail_delivery(&ws_home, &bot_bilat, None)
            .await
            .unwrap()
    );

    // 2. Unapproved (Absent) peer W2 refused across access + production CP1 + CP2 + CP3.
    assert!(
        !runtime
            .admit_switchboard_bot_workspace_access(&bot_bilat, &ws_peer)
            .await
            .unwrap()
    );
    assert_eq!(
        send_from_bot(5031, &bot_bilat, &sess_peer, "Blocked absent peer").await,
        CentralMailResult::Refused(CentralMailRefusal::Workspace(
            m::RefusalReason::WorkspaceNotAllowed
        ))
    );
    assert!(
        !runtime
            .admit_switchboard_bot_notice_fanout(
                &ws_peer,
                &bot_bilat,
                Some(&shared_thread_id),
                &shared_thread_ref,
            )
            .await
            .unwrap()
    );
    assert!(
        !runtime
            .admit_switchboard_bot_mail_delivery(&ws_peer, &bot_bilat, None)
            .await
            .unwrap()
    );

    // 3. Proposed (not yet accepted) W <-> W2 still refused across access + production CP1 + CP2 + CP3.
    let proposed = runtime
        .execute_workspace_collaboration(WorkspaceCollaborationCommand {
            caller: owner.clone(),
            operation: WorkspaceCollaborationOperation::Propose {
                request_id: id(5020),
                proposing_workspace_id: ws_home.clone(),
                peer_workspace_id: ws_peer.clone(),
            },
        })
        .await
        .unwrap();
    let WorkspaceCollaborationResult::Done {
        answer: WorkspaceCollaborationAnswer::Proposed { collaboration, .. },
    } = proposed
    else {
        panic!("expected Proposed, got {proposed:?}");
    };
    let collab_id = collaboration.collaboration_id().clone();
    assert!(
        !runtime
            .admit_switchboard_bot_workspace_access(&bot_bilat, &ws_peer)
            .await
            .unwrap()
    );
    assert_eq!(
        send_from_bot(5032, &bot_bilat, &sess_peer, "Blocked proposed peer").await,
        CentralMailResult::Refused(CentralMailRefusal::Workspace(
            m::RefusalReason::WorkspaceNotAllowed
        ))
    );
    // Uninvited Proposed CP2 check:
    assert!(
        !runtime
            .admit_switchboard_bot_notice_fanout(
                &ws_peer,
                &bot_bilat,
                Some(&shared_thread_id),
                &shared_thread_ref,
            )
            .await
            .unwrap()
    );
    // Invited-while-Proposed CP2 check (Finding 3): satisfy the invitation row for `collab_id`
    // while `collab_id` is STILL `Proposed` so CP2 must genuinely fail on `bilateral_state.is_active()`!
    let at_iso = chrono::DateTime::from_timestamp(now_s, 0)
        .unwrap()
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let seed_proposed_invite = runtime
        .runtime()
        .statement_host()
        .run_batch(StatementBatch {
            statements: vec![GuardedStatement {
                statement: Statement {
                    sql: "INSERT INTO workspace_shared_threads(host_workspace_id,thread_id,invited_workspace_id,collaboration_id,invited_by_person_id,invited_at,created_at,updated_at) VALUES (?,?,?,?,?,?,?,?)",
                    args: vec![
                        text(&ws_peer),
                        text(&shared_thread_id),
                        text(&ws_home),
                        text(&collab_id),
                        text(signed::OWNER),
                        text(&at_iso),
                        text(&at_iso),
                        text(&at_iso),
                    ],
                },
                expect: RowExpectation::Exactly(1),
            }],
            alarm: AlarmUpdate::Unchanged,
        })
        .await
        .unwrap();
    assert!(matches!(seed_proposed_invite, BatchOutcome::Applied { .. }));
    assert!(
        !runtime
            .admit_switchboard_bot_notice_fanout(
                &ws_peer,
                &bot_bilat,
                Some(&shared_thread_id),
                &shared_thread_ref,
            )
            .await
            .unwrap(),
        "CP2 must refuse even an invited thread while bilateral collaboration is still Proposed"
    );
    let clean_proposed_invite = runtime
        .runtime()
        .statement_host()
        .run_batch(StatementBatch {
            statements: vec![GuardedStatement {
                statement: Statement {
                    sql: "DELETE FROM workspace_shared_threads WHERE host_workspace_id = ? AND thread_id = ? AND invited_workspace_id = ?",
                    args: vec![text(&ws_peer), text(&shared_thread_id), text(&ws_home)],
                },
                expect: RowExpectation::Exactly(1),
            }],
            alarm: AlarmUpdate::Unchanged,
        })
        .await
        .unwrap();
    assert!(matches!(
        clean_proposed_invite,
        BatchOutcome::Applied { .. }
    ));
    assert!(
        !runtime
            .admit_switchboard_bot_mail_delivery(&ws_peer, &bot_bilat, None)
            .await
            .unwrap()
    );

    // 4. Accept bilateral W <-> W2 AND invite ws_home to shared_thread_id.
    assert!(matches!(
        runtime
            .execute_workspace_collaboration(WorkspaceCollaborationCommand {
                caller: owner.clone(),
                operation: WorkspaceCollaborationOperation::Accept {
                    request_id: id(5021),
                    collaboration_id: collab_id.clone(),
                    accepting_workspace_id: ws_peer.clone(),
                },
            })
            .await
            .unwrap(),
        WorkspaceCollaborationResult::Done {
            answer: WorkspaceCollaborationAnswer::Accepted { .. }
        }
    ));
    assert!(matches!(
        runtime
            .execute_workspace_collaboration(WorkspaceCollaborationCommand {
                caller: owner.clone(),
                operation: WorkspaceCollaborationOperation::InviteWorkspaceToThread {
                    request_id: id(5022),
                    host_workspace_id: ws_peer.clone(),
                    thread_id: shared_thread_id.clone(),
                    invited_workspace_id: ws_home.clone(),
                },
            })
            .await
            .unwrap(),
        WorkspaceCollaborationResult::Done {
            answer: WorkspaceCollaborationAnswer::SharedThreadInvited { .. }
        }
    ));

    // Active bilateral W <-> W2 admits DMs & invited shared thread, blocks internal project,
    // internal work log, and uninvited thread.
    for bot in [&bot_bilat, &bot_self] {
        assert!(
            runtime
                .admit_switchboard_bot_workspace_access(bot, &ws_peer)
                .await
                .unwrap()
        );
        assert!(
            runtime
                .admit_switchboard_bot_direct_send_to_session(bot, &sess_peer)
                .await
                .unwrap()
        );
        assert!(
            runtime
                .admit_switchboard_bot_notice_fanout(
                    &ws_peer,
                    bot,
                    Some(&shared_thread_id),
                    &shared_thread_ref,
                )
                .await
                .unwrap()
        );
        assert!(
            runtime
                .admit_switchboard_bot_mail_delivery(&ws_peer, bot, None)
                .await
                .unwrap()
        );
        assert!(
            runtime
                .admit_switchboard_bot_mail_delivery(
                    &ws_peer,
                    bot,
                    Some((&shared_thread_ref, Some(&shared_thread_id))),
                )
                .await
                .unwrap()
        );
        assert!(
            !runtime
                .admit_switchboard_bot_notice_fanout(
                    &ws_peer,
                    bot,
                    Some(&shared_thread_id),
                    &private_project,
                )
                .await
                .unwrap()
        );
        assert!(
            !runtime
                .admit_switchboard_bot_notice_fanout(
                    &ws_peer,
                    bot,
                    Some(&shared_thread_id),
                    &private_worklog,
                )
                .await
                .unwrap()
        );
        assert!(
            !runtime
                .admit_switchboard_bot_notice_fanout(
                    &ws_peer,
                    bot,
                    Some(&uninvited_thread_id),
                    &uninvited_thread_ref,
                )
                .await
                .unwrap()
        );
        assert!(
            !runtime
                .admit_switchboard_bot_mail_delivery(
                    &ws_peer,
                    bot,
                    Some((&private_project, Some(&shared_thread_id))),
                )
                .await
                .unwrap()
        );
        assert!(
            !runtime
                .admit_switchboard_bot_mail_delivery(
                    &ws_peer,
                    bot,
                    Some((&uninvited_thread_ref, Some(&uninvited_thread_id))),
                )
                .await
                .unwrap()
        );
    }

    // 4b. Enqueue real bot DMs via PRODUCTION CP1 (`send_direct_message_from_switchboard_bot`),
    // verify idempotent replay, then prove BOTH CP1 and ordinary CP3 react immediately to
    // live recipient machine allowance withdrawal!
    let msg_from_bot_self =
        match send_from_bot(5230, &bot_self, &sess_peer, "Direct from bot_self").await {
            CentralMailResult::Done(CentralMailAnswer::Queued { message_id }) => message_id,
            other => panic!("expected Queued from bot_self CP1, got {other:?}"),
        };
    assert_eq!(
        send_from_bot(5230, &bot_self, &sess_peer, "Direct from bot_self").await,
        CentralMailResult::Done(CentralMailAnswer::Queued {
            message_id: msg_from_bot_self.clone()
        }),
        "production bot direct send must replay idempotently on identical request_id"
    );
    let msg_from_bot_bilat =
        match send_from_bot(5231, &bot_bilat, &sess_peer, "Direct from bot_bilat").await {
            CentralMailResult::Done(CentralMailAnswer::Queued { message_id }) => message_id,
            other => panic!("expected Queued from bot_bilat CP1, got {other:?}"),
        };

    // Pre-revocation ordinary CP3: BOTH production-enqueued bot DMs are offered & Ready.
    let WelcomeDeliveryPage::Ready(before_rows) = runtime
        .windowed_welcome_page(&peer_attachment, None)
        .await
        .unwrap()
    else {
        panic!("expected Ready welcome page while bots & bilateral & allowance are active");
    };
    let before_ids: Vec<MessageId> = before_rows
        .into_iter()
        .map(|row| row.message.message_id)
        .collect();
    assert!(before_ids.contains(&msg_from_bot_self));
    assert!(before_ids.contains(&msg_from_bot_bilat));
    assert!(matches!(
        runtime
            .prepare_windowed_delivery(&peer_attachment, &msg_from_bot_self)
            .await
            .unwrap(),
        WindowedDeliveryDecision::Ready(_)
    ));
    assert!(matches!(
        runtime
            .prepare_windowed_delivery(&peer_attachment, &msg_from_bot_bilat)
            .await
            .unwrap(),
        WindowedDeliveryDecision::Ready(_)
    ));

    // Withdraw ONLY recipient machine_peer's allowance on ws_peer (bots & bilateral stay Active):
    // BOTH production CP1 and ordinary production CP3 MUST refuse immediately!
    set_allowance_state(
        &f.host,
        &org,
        &machine_peer,
        &ws_peer,
        "withdrawn",
        now_s + 1,
    )
    .await;
    assert!(
        !runtime
            .admit_switchboard_bot_direct_send_to_session(&bot_bilat, &sess_peer)
            .await
            .unwrap(),
        "CP1 must read live recipient machine workspace allowance (never hardcoded Active)"
    );
    assert_eq!(
        send_from_bot(
            5232,
            &bot_bilat,
            &sess_peer,
            "Blocked by withdrawn recipient allowance"
        )
        .await,
        CentralMailResult::Refused(CentralMailRefusal::Workspace(
            m::RefusalReason::WorkspaceNotAllowed
        ))
    );
    let WelcomeDeliveryPage::Ready(after_withdraw) = runtime
        .windowed_welcome_page(&peer_attachment, None)
        .await
        .unwrap()
    else {
        panic!("expected Ready empty welcome page after recipient allowance withdrawal");
    };
    assert!(after_withdraw.is_empty());
    assert!(matches!(
        runtime
            .prepare_windowed_delivery(&peer_attachment, &msg_from_bot_self)
            .await
            .unwrap(),
        WindowedDeliveryDecision::Ineligible
    ));
    assert!(matches!(
        runtime
            .prepare_windowed_delivery(&peer_attachment, &msg_from_bot_bilat)
            .await
            .unwrap(),
        WindowedDeliveryDecision::Ineligible
    ));
    // Restore machine_peer allowance to Active before testing bot & bilateral revocations.
    set_allowance_state(&f.host, &org, &machine_peer, &ws_peer, "active", now_s + 2).await;

    // 5. Immediate stop on BOT REVOCATION (while bilateral W <-> W2 & peer allowance stay Active):
    assert!(matches!(
        runtime
            .execute_switchboard_bot(SwitchboardBotCommand {
                caller: owner.clone(),
                operation: SwitchboardBotOperation::RevokeBot {
                    request_id: id(5023),
                    bot_id: bot_self.clone(),
                },
            })
            .await
            .unwrap(),
        SwitchboardBotResult::Done {
            answer: SwitchboardBotAnswer::Revoked { .. }
        }
    ));
    assert_eq!(
        send_from_bot(5233, &bot_self, &sess_peer, "Blocked by bot revoke").await,
        CentralMailResult::Refused(CentralMailRefusal::Workspace(
            m::RefusalReason::WorkspaceNotAllowed
        ))
    );
    let WelcomeDeliveryPage::Ready(after_bot_revoke) = runtime
        .windowed_welcome_page(&peer_attachment, None)
        .await
        .unwrap()
    else {
        panic!("expected Ready welcome page after bot_self revocation");
    };
    let after_bot_ids: Vec<MessageId> = after_bot_revoke
        .into_iter()
        .map(|row| row.message.message_id)
        .collect();
    assert!(!after_bot_ids.contains(&msg_from_bot_self));
    assert!(after_bot_ids.contains(&msg_from_bot_bilat));
    assert!(matches!(
        runtime
            .prepare_windowed_delivery(&peer_attachment, &msg_from_bot_self)
            .await
            .unwrap(),
        WindowedDeliveryDecision::Ineligible
    ));
    assert!(matches!(
        runtime
            .prepare_windowed_delivery(&peer_attachment, &msg_from_bot_bilat)
            .await
            .unwrap(),
        WindowedDeliveryDecision::Ready(_)
    ));
    assert!(
        !runtime
            .admit_switchboard_bot_workspace_access(&bot_self, &ws_home)
            .await
            .unwrap()
    );
    assert!(
        !runtime
            .admit_switchboard_bot_notice_fanout(
                &ws_peer,
                &bot_self,
                Some(&shared_thread_id),
                &shared_thread_ref,
            )
            .await
            .unwrap()
    );
    assert!(
        !runtime
            .admit_switchboard_bot_mail_delivery(&ws_peer, &bot_self, None)
            .await
            .unwrap()
    );
    assert!(
        !runtime
            .admit_switchboard_bot_mail_delivery(
                &ws_peer,
                &bot_self,
                Some((&shared_thread_ref, Some(&shared_thread_id))),
            )
            .await
            .unwrap()
    );

    // 6. Immediate stop on BILATERAL REVOCATION (while bot_bilat & peer allowance stay Active):
    assert!(matches!(
        runtime
            .execute_workspace_collaboration(WorkspaceCollaborationCommand {
                caller: owner,
                operation: WorkspaceCollaborationOperation::Revoke {
                    request_id: id(5024),
                    collaboration_id: collab_id,
                    revoking_workspace_id: ws_home.clone(),
                },
            })
            .await
            .unwrap(),
        WorkspaceCollaborationResult::Done {
            answer: WorkspaceCollaborationAnswer::Revoked { .. }
        }
    ));
    assert_eq!(
        send_from_bot(5234, &bot_bilat, &sess_peer, "Blocked by bilateral revoke").await,
        CentralMailResult::Refused(CentralMailRefusal::Workspace(
            m::RefusalReason::WorkspaceNotAllowed
        ))
    );
    // Home workspace direct send from bot_bilat still works after peer bilateral revocation!
    assert!(matches!(
        send_from_bot(
            5235,
            &bot_bilat,
            &sess_home,
            "Home DM after bilateral revoke"
        )
        .await,
        CentralMailResult::Done(CentralMailAnswer::Queued { .. })
    ));
    let WelcomeDeliveryPage::Ready(after_bilat_revoke) = runtime
        .windowed_welcome_page(&peer_attachment, None)
        .await
        .unwrap()
    else {
        panic!("expected Ready empty welcome page after bilateral revocation");
    };
    assert!(after_bilat_revoke.is_empty());
    assert!(matches!(
        runtime
            .prepare_windowed_delivery(&peer_attachment, &msg_from_bot_bilat)
            .await
            .unwrap(),
        WindowedDeliveryDecision::Ineligible
    ));
    assert!(
        runtime
            .admit_switchboard_bot_workspace_access(&bot_bilat, &ws_home)
            .await
            .unwrap()
    );
    assert!(
        !runtime
            .admit_switchboard_bot_workspace_access(&bot_bilat, &ws_peer)
            .await
            .unwrap()
    );
    assert!(
        !runtime
            .admit_switchboard_bot_notice_fanout(
                &ws_peer,
                &bot_bilat,
                Some(&shared_thread_id),
                &shared_thread_ref,
            )
            .await
            .unwrap()
    );
    assert!(
        !runtime
            .admit_switchboard_bot_mail_delivery(&ws_peer, &bot_bilat, None)
            .await
            .unwrap()
    );
    assert!(
        !runtime
            .admit_switchboard_bot_mail_delivery(
                &ws_peer,
                &bot_bilat,
                Some((&shared_thread_ref, Some(&shared_thread_id))),
            )
            .await
            .unwrap()
    );

    f.host.close().await;
}
