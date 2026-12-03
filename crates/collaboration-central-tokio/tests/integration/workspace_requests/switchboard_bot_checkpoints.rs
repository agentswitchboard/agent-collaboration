//! Dual-host V2 parity (Tokio): Switchboard bot shared workspace boundary and bilateral
//! `W <-> W2` three-checkpoint enforcement (home workspace `W`, unapproved/proposed `W2`,
//! active bilateral DMs + invited shared threads vs internal projects/work logs/uninvited threads,
//! and immediate stop upon EITHER bilateral revocation OR bot revocation OR invitation revocation).
use super::support::*;
use super::workspace_collaboration::{
    SessionSeed, create_named_workspace, person_caller, seed_allowance_and_session,
};
use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, RowExpectation, Statement, StatementBatch,
};
use fleet_contracts::mail_link::{WelcomeDeliveryPage, WindowedDeliveryDecision};
use router_clock::RuntimeClock;
use workspace_ids::{
    ActorIdentityId, MachineId, MessageId, ProjectId, SessionRef, ThreadId, WorkLogEntryId,
    WorkspaceId,
};
use workspace_model as m;
use workspace_model::central_mail::{MessageBody, MessageDelivery, MessageSender};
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
    let runtime = f.host.central(f.caller.organization_id()).await.unwrap();
    let owner = person_caller(signed::OWNER);

    let ws_home = create_named_workspace(&f.host, &f.caller, 5001, "Bot Home W").await;
    let ws_peer = f.workspace.clone();

    // Create an area and a real thread inside ws_peer so InviteWorkspaceToThread succeeds.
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

    // Register two active bots in ws_home (bot_bilat tests bilateral revocation; bot_self tests bot revocation).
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

    // 1. Home workspace W succeeds across access + CP1 + CP2 + CP3 while Active.
    assert!(
        runtime
            .admit_switchboard_bot_workspace_access(&bot_bilat, &ws_home)
            .await
            .unwrap()
    );
    assert!(
        runtime
            .admit_switchboard_bot_direct_send(&bot_bilat, &ws_home)
            .await
            .unwrap()
    );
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

    // 2. Unapproved (Absent) peer W2 refused across access + CP1 + CP2 + CP3.
    assert!(
        !runtime
            .admit_switchboard_bot_workspace_access(&bot_bilat, &ws_peer)
            .await
            .unwrap()
    );
    assert!(
        !runtime
            .admit_switchboard_bot_direct_send(&bot_bilat, &ws_peer)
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

    // 3. Proposed (not yet accepted) W <-> W2 still refused across access + CP1 + CP2 + CP3.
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
    assert!(
        !runtime
            .admit_switchboard_bot_direct_send(&bot_bilat, &ws_peer)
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

    // 4. Accept bilateral W <-> W2 AND invite ws_home to shared_thread_id!
    let accepted = runtime
        .execute_workspace_collaboration(WorkspaceCollaborationCommand {
            caller: owner.clone(),
            operation: WorkspaceCollaborationOperation::Accept {
                request_id: id(5021),
                collaboration_id: collab_id.clone(),
                accepting_workspace_id: ws_peer.clone(),
            },
        })
        .await
        .unwrap();
    assert!(matches!(
        accepted,
        WorkspaceCollaborationResult::Done {
            answer: WorkspaceCollaborationAnswer::Accepted { .. }
        }
    ));
    let invited = runtime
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
        .unwrap();
    assert!(matches!(
        invited,
        WorkspaceCollaborationResult::Done {
            answer: WorkspaceCollaborationAnswer::SharedThreadInvited { .. }
        }
    ));

    // Active bilateral W <-> W2 admits DMs & invited shared thread, blocks internal project,
    // internal work log, and uninvited thread!
    for bot in [&bot_bilat, &bot_self] {
        assert!(
            runtime
                .admit_switchboard_bot_workspace_access(bot, &ws_peer)
                .await
                .unwrap()
        );
        assert!(
            runtime
                .admit_switchboard_bot_direct_send(bot, &ws_peer)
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
        // Private resources and uninvited threads MUST be blocked even while bilateral is Active!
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

    // 4b. Seed a registered peer session in ws_peer + queue two ordinary direct mail_messages rows
    // sent by bot_self & bot_bilat so ordinary production CP3 (windowed_welcome_page +
    // prepare_windowed_delivery) is proven live while Active and across BOTH revocations!
    let org = f.caller.organization_id().clone();
    let now_s = f.clock.utc_now().timestamp();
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

    let queue_bot_direct = |msg_num: u32,
                            sender_bot: &workspace_ids::SwitchboardBotId,
                            body_text: &str| {
        let rt = runtime.clone();
        let sess_peer = sess_peer.clone();
        let sender_actor: ActorIdentityId = sender_bot.as_str().parse().unwrap();
        let msg_id: MessageId = id(msg_num);
        let sender_json = serde_json::to_string(&MessageSender::Actor(sender_actor)).unwrap();
        let target_json = serde_json::to_string(&sess_peer).unwrap();
        let body_json = serde_json::to_string(&MessageBody::Direct {
            body: body_text.to_owned().try_into().unwrap(),
            delivery: MessageDelivery::Auto,
            reply_to: None,
        })
        .unwrap();
        let created_at = chrono::DateTime::from_timestamp(now_s, 0)
            .unwrap()
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let cancel_due_at = chrono::DateTime::from_timestamp(now_s + 300, 0)
            .unwrap()
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let window_ends = chrono::DateTime::from_timestamp(now_s + 270, 0)
            .unwrap()
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        async move {
            let outcome = rt
                .runtime()
                .statement_host()
                .run_batch(StatementBatch {
                    statements: vec![GuardedStatement {
                        statement: Statement {
                            sql: "INSERT INTO mail_messages(message_id,sender,target_machine_id,target_session,message_kind,body,state,created_at,updated_at,cancel_due_at,delivery_window_ends_at) VALUES (?,?,?,?,'direct',?,'queued',?,?,?,?)",
                            args: vec![
                                text(&msg_id),
                                text(&sender_json),
                                text(&sess_peer.machine_id),
                                text(&target_json),
                                text(&body_json),
                                text(&created_at),
                                text(&created_at),
                                text(&cancel_due_at),
                                text(&window_ends),
                            ],
                        },
                        expect: RowExpectation::Exactly(1),
                    }],
                    alarm: AlarmUpdate::Unchanged,
                })
                .await
                .unwrap();
            assert!(matches!(outcome, BatchOutcome::Applied { .. }));
            msg_id
        }
    };
    let msg_from_bot_self = queue_bot_direct(5230, &bot_self, "Direct from bot_self").await;
    let msg_from_bot_bilat = queue_bot_direct(5231, &bot_bilat, "Direct from bot_bilat").await;

    // Pre-revocation ordinary CP3: BOTH queued bot DMs appear on welcome page AND are Ready.
    let WelcomeDeliveryPage::Ready(before_rows) = runtime
        .windowed_welcome_page(&peer_attachment, None)
        .await
        .unwrap()
    else {
        panic!("expected Ready welcome page while bots & bilateral are active");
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

    // 5. Immediate stop on BOT REVOCATION (while bilateral W <-> W2 stays Active!):
    // Both home W and cross-workspace W <-> W2 stop immediately across CP1/CP2/CP3!
    let revoked_bot = runtime
        .execute_switchboard_bot(SwitchboardBotCommand {
            caller: owner.clone(),
            operation: SwitchboardBotOperation::RevokeBot {
                request_id: id(5023),
                bot_id: bot_self.clone(),
            },
        })
        .await
        .unwrap();
    assert!(matches!(
        revoked_bot,
        SwitchboardBotResult::Done {
            answer: SwitchboardBotAnswer::Revoked { .. }
        }
    ));
    // Ordinary CP3 immediately blocks msg_from_bot_self while msg_from_bot_bilat stays Ready!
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
            .admit_switchboard_bot_direct_send(&bot_self, &ws_peer)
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

    // 6. Immediate stop on BILATERAL REVOCATION (while bot_bilat stays Active!):
    // Cross-workspace W <-> W2 stops across CP1/CP2/CP3, while home workspace W still works!
    let revoked_collab = runtime
        .execute_workspace_collaboration(WorkspaceCollaborationCommand {
            caller: owner,
            operation: WorkspaceCollaborationOperation::Revoke {
                request_id: id(5024),
                collaboration_id: collab_id,
                revoking_workspace_id: ws_home.clone(),
            },
        })
        .await
        .unwrap();
    assert!(matches!(
        revoked_collab,
        WorkspaceCollaborationResult::Done {
            answer: WorkspaceCollaborationAnswer::Revoked { .. }
        }
    ));
    // Ordinary CP3 now excludes msg_from_bot_bilat too (welcome page empty + Ineligible)!
    let WelcomeDeliveryPage::Ready(after_bilat_revoke) = runtime
        .windowed_welcome_page(&peer_attachment, None)
        .await
        .unwrap()
    else {
        panic!("expected Ready empty welcome page after bilateral revocation");
    };
    assert!(
        after_bilat_revoke.is_empty(),
        "ordinary CP3 welcome page must exclude bot DM after bilateral revocation"
    );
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
            .admit_switchboard_bot_direct_send(&bot_bilat, &ws_peer)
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
