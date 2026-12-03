//! Dual-host V2 parity (Tokio): Switchboard bot shared workspace boundary and bilateral
//! `W <-> W2` three-checkpoint enforcement (home workspace `W`, unapproved/proposed `W2`,
//! active bilateral DMs + invited shared threads vs internal projects/work logs/uninvited threads,
//! and immediate stop upon EITHER bilateral revocation OR bot revocation OR invitation revocation).
use super::support::*;
use super::workspace_collaboration::{create_named_workspace, person_caller};
use workspace_ids::{ProjectId, ThreadId, WorkLogEntryId};
use workspace_model as m;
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
