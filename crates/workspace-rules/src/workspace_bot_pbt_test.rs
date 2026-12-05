//! Tier 2 Hegel property campaign (`hegeltest = "=0.52.6"`, 320 stateful sequences):
//! Workspace bot single-home registration (`0`, `1`, `2+` workspaces; internal vs external
//! webhook harnesses; person vs session caller), isolated internal session lifecycle, shared
//! home-workspace & bilateral `W <-> W2` 3-checkpoint enforcement (bot revocation vs bilateral
//! revocation vs private resources vs genuinely revoked invitations), and workspace-anchored
//! approval provenance (`origin_kind = workspace_bot`, `machine_id = None`).
//!
//! Expected outcomes and full view records are computed by an independent pure spec oracle
//! (`workspace_bot_pbt_oracle_test.rs`) without importing any production helper; all 35 branch
//! counters are asserted `> 0` across 320 sequences.
#[path = "workspace_bot_pbt_oracle_test.rs"]
mod oracle;

use self::oracle::{
    BotReach, BotWorld, OracleBilateral, OracleBot, OracleSession, WORKSPACES, approval_summary,
    assert_approval_matches_oracle, bot_name, bump, make_caller, ordered_pair, person_id,
    thread_id, ws,
};
use crate::fixtures::id;
use crate::workspace_bot_rules::{
    ValidatedBotRegistration, WorkspaceBotDirectSendCheck, WorkspaceBotMailDeliveryCheck,
    WorkspaceBotNoticeCheck, WorkspaceBotWorkspaceAccessCheck, admit_workspace_bot_direct_send,
    admit_workspace_bot_mail_delivery, admit_workspace_bot_notice_fanout,
    admit_workspace_bot_workspace_access, apply_workspace_bot_revocation,
    build_registered_workspace_bot, build_workspace_bot_approval_provenance,
    end_workspace_bot_internal_session, start_workspace_bot_internal_session,
    validate_workspace_bot_registration,
};
use crate::workspace_collaboration_checkpoints::{
    DirectSendEnqueueDecision, DirectSendEnqueueRefusal, MachineWorkspaceAllowance,
    MailDeliveryBlock, MailDeliveryDecision, MailDeliveryScope, WorkspaceDrainNoticeDecision,
    WorkspaceDrainNoticeSkip, WorkspaceResourceVisibility,
};
use hegel::generators as gs;
use workspace_model::workspace_bot_wire::{
    BotHarnessSubmission, BotInternalSessionState, WorkspaceBotHarnessKind, WorkspaceBotRefusal,
    WorkspaceBotState,
};
use workspace_model::{ApprovalRequestId, BotSessionId, WorkspaceBotId, WorkspaceId};

const CAMPAIGN_CASES: u64 = 320;

fn step_register(tc: &hegel::TestCase, reach: &BotReach, world: &mut BotWorld) {
    let is_person = tc.draw(gs::integers::<u8>().max_value(4)) != 0;
    let person_idx = usize::from(tc.draw(gs::integers::<u8>().max_value(2)));
    let caller = make_caller(is_person, person_idx);
    let harness = match tc.draw(gs::integers::<u8>().max_value(3)) {
        0 => BotHarnessSubmission::PiDurable,
        1 => BotHarnessSubmission::OssHarness,
        2 => BotHarnessSubmission::PiDurable,
        _ => BotHarnessSubmission::ExternalWebhook,
    };
    let ws_count = match tc.draw(gs::integers::<u8>().max_value(4)) {
        0 => 0,
        1 | 2 => 1,
        3 => 2,
        _ => 3,
    };
    let home_workspaces: Vec<WorkspaceId> = (0..ws_count)
        .map(|i| {
            let idx = (usize::from(tc.draw(gs::integers::<u8>().max_value(2))) + i) % WORKSPACES;
            ws(idx)
        })
        .collect();
    let actual = validate_workspace_bot_registration(&caller, &home_workspaces, harness);
    if !is_person {
        assert_eq!(actual, Err(WorkspaceBotRefusal::PersonCallerRequired {}));
        bump(&reach.reg_refused_non_person);
    } else if ws_count == 0 {
        match harness {
            BotHarnessSubmission::ExternalWebhook => {
                assert_eq!(
                    actual,
                    Err(WorkspaceBotRefusal::ExternalWebhookBotNotAllowed {})
                );
                bump(&reach.reg_refused_external_webhook);
            }
            BotHarnessSubmission::PiDurable | BotHarnessSubmission::OssHarness => {
                assert_eq!(actual, Err(WorkspaceBotRefusal::HomeWorkspaceRequired {}));
                bump(&reach.reg_refused_zero_ws);
            }
        }
    } else if ws_count >= 2 {
        match harness {
            BotHarnessSubmission::ExternalWebhook => {
                assert_eq!(
                    actual,
                    Err(WorkspaceBotRefusal::ExternalWebhookBotNotAllowed {})
                );
                bump(&reach.reg_refused_external_webhook);
            }
            BotHarnessSubmission::PiDurable | BotHarnessSubmission::OssHarness => {
                assert_eq!(
                    actual,
                    Err(WorkspaceBotRefusal::MultipleHomeWorkspacesNotAllowed {
                        count: u32::try_from(ws_count).unwrap(),
                    })
                );
                bump(&reach.reg_refused_multi_ws);
            }
        }
    } else {
        let expected_harness = match harness {
            BotHarnessSubmission::PiDurable => {
                bump(&reach.reg_pi_durable_ok);
                WorkspaceBotHarnessKind::PiDurable
            }
            BotHarnessSubmission::OssHarness => {
                bump(&reach.reg_oss_harness_ok);
                WorkspaceBotHarnessKind::OssHarness
            }
            BotHarnessSubmission::ExternalWebhook => {
                assert_eq!(
                    actual,
                    Err(WorkspaceBotRefusal::ExternalWebhookBotNotAllowed {})
                );
                bump(&reach.reg_refused_external_webhook);
                return;
            }
        };
        let validated = actual.unwrap();
        let expected_person = person_id(person_idx);
        assert_eq!(
            validated,
            ValidatedBotRegistration {
                registered_by_person_id: expected_person.clone(),
                home_workspace_id: home_workspaces[0].clone(),
                harness_kind: expected_harness,
            }
        );
        if world.bots.len() < 5 {
            let home_ws_idx = (0..WORKSPACES)
                .find(|&idx| ws(idx) == home_workspaces[0])
                .unwrap();
            let raw = world.alloc();
            let at = world.tick();
            let bot_id: WorkspaceBotId = id(raw);
            let display_name = bot_name(raw);
            let view = build_registered_workspace_bot(
                bot_id.clone(),
                &validated,
                display_name.clone(),
                at,
            );
            let oracle_bot = OracleBot {
                view: view.clone(),
                bot_id,
                home_ws_idx,
                display_name,
                harness_kind: expected_harness,
                registered_by: expected_person,
                revoked_by: None,
                revoked_at: None,
                created_at: at,
                updated_at: at,
                active: true,
            };
            oracle_bot.assert_matches_view(&view);
            world.bots.push(oracle_bot);
        }
    }
}

fn step_revoke(tc: &hegel::TestCase, reach: &BotReach, world: &mut BotWorld) {
    if world.bots.is_empty() {
        return;
    }
    let idx = usize::from(
        tc.draw(gs::integers::<u8>().max_value(u8::try_from(world.bots.len() - 1).unwrap())),
    );
    let is_person = tc.draw(gs::integers::<u8>().max_value(4)) != 0;
    let person_idx = usize::from(tc.draw(gs::integers::<u8>().max_value(2)));
    let caller = make_caller(is_person, person_idx);
    let at = world.tick();
    let bot = &mut world.bots[idx];
    let actual = apply_workspace_bot_revocation(&caller, &bot.view, at);
    if !is_person {
        assert_eq!(actual, Err(WorkspaceBotRefusal::PersonCallerRequired {}));
        bump(&reach.revoke_non_person);
    } else if !bot.active {
        assert_eq!(
            actual,
            Err(WorkspaceBotRefusal::BotAlreadyRevoked {
                bot_id: bot.bot_id.clone(),
            })
        );
        bump(&reach.revoke_already_revoked);
    } else {
        let next = actual.unwrap();
        bot.active = false;
        bot.revoked_by = Some(person_id(person_idx));
        bot.revoked_at = Some(at);
        bot.updated_at = at;
        bot.assert_matches_view(&next);
        bot.view = next;
        bump(&reach.revoke_ok);
    }
}

fn step_session_and_approval(tc: &hegel::TestCase, reach: &BotReach, world: &mut BotWorld) {
    if world.bots.is_empty() {
        return;
    }
    let bot_idx = usize::from(
        tc.draw(gs::integers::<u8>().max_value(u8::try_from(world.bots.len() - 1).unwrap())),
    );
    match tc.draw(gs::integers::<u8>().max_value(2)) {
        0 => {
            let sid: BotSessionId = id(world.alloc());
            let at = world.tick();
            let bot = &world.bots[bot_idx];
            let actual = start_workspace_bot_internal_session(&bot.view, sid.clone(), at);
            if !bot.active {
                assert_eq!(
                    actual,
                    Err(WorkspaceBotRefusal::BotNotActive {
                        bot_id: bot.bot_id.clone(),
                        state: WorkspaceBotState::Revoked,
                    })
                );
                bump(&reach.session_start_bot_revoked);
            } else {
                let view = actual.unwrap();
                let oracle_sess = OracleSession {
                    view: view.clone(),
                    bot_session_id: sid,
                    owner_bot_idx: bot_idx,
                    bot_id: bot.bot_id.clone(),
                    home_ws_idx: bot.home_ws_idx,
                    started_at: at,
                    ended_at: None,
                    created_at: at,
                    updated_at: at,
                    active: true,
                };
                oracle_sess.assert_matches_view(&view);
                if world.sessions.len() < 8 {
                    world.sessions.push(oracle_sess);
                }
                bump(&reach.session_start_ok);
            }
        }
        1 => {
            if world.sessions.is_empty() {
                return;
            }
            let s_idx = usize::from(tc.draw(
                gs::integers::<u8>().max_value(u8::try_from(world.sessions.len() - 1).unwrap()),
            ));
            let target_bot_idx = if tc.draw(gs::integers::<u8>().max_value(3)) != 0 {
                world.sessions[s_idx].owner_bot_idx
            } else {
                bot_idx
            };
            let at = world.tick();
            let target_bot_id = world.bots[target_bot_idx].bot_id.clone();
            let sess = &mut world.sessions[s_idx];
            let actual = end_workspace_bot_internal_session(&target_bot_id, &sess.view, at);
            if sess.owner_bot_idx != target_bot_idx {
                assert_eq!(
                    actual,
                    Err(WorkspaceBotRefusal::BotSessionNotOwnedByBot {
                        bot_id: target_bot_id,
                        bot_session_id: sess.bot_session_id.clone(),
                    })
                );
                bump(&reach.session_end_foreign_bot);
            } else if !sess.active {
                assert_eq!(
                    actual,
                    Err(WorkspaceBotRefusal::BotSessionAlreadyEnded {
                        bot_session_id: sess.bot_session_id.clone(),
                    })
                );
                bump(&reach.session_end_already_ended);
            } else {
                let next = actual.unwrap();
                sess.active = false;
                sess.ended_at = Some(at);
                sess.updated_at = at;
                sess.assert_matches_view(&next);
                sess.view = next;
                bump(&reach.session_end_ok);
            }
        }
        _ => {
            let aid: ApprovalRequestId = id(world.alloc());
            let at = world.tick();
            let summary = approval_summary(world.step);
            let (chosen_bot_idx, s_idx) =
                if world.sessions.is_empty() || tc.draw(gs::integers::<u8>().max_value(3)) == 0 {
                    (bot_idx, None)
                } else {
                    let mode = tc.draw(gs::integers::<u8>().max_value(2));
                    if mode == 0 {
                        let ended_owned: Vec<usize> = world
                            .sessions
                            .iter()
                            .enumerate()
                            .filter(|(_, s)| !s.active && world.bots[s.owner_bot_idx].active)
                            .map(|(i, _)| i)
                            .collect();
                        if let Some(&picked) = ended_owned.first() {
                            (world.sessions[picked].owner_bot_idx, Some(picked))
                        } else {
                            let any_idx = usize::from(
                                tc.draw(
                                    gs::integers::<u8>()
                                        .max_value(u8::try_from(world.sessions.len() - 1).unwrap()),
                                ),
                            );
                            (bot_idx, Some(any_idx))
                        }
                    } else if mode == 1 {
                        let any_idx = usize::from(
                            tc.draw(
                                gs::integers::<u8>()
                                    .max_value(u8::try_from(world.sessions.len() - 1).unwrap()),
                            ),
                        );
                        (world.sessions[any_idx].owner_bot_idx, Some(any_idx))
                    } else {
                        let any_idx = usize::from(
                            tc.draw(
                                gs::integers::<u8>()
                                    .max_value(u8::try_from(world.sessions.len() - 1).unwrap()),
                            ),
                        );
                        (bot_idx, Some(any_idx))
                    }
                };
            let bot = &world.bots[chosen_bot_idx];
            let sess_ref = s_idx.map(|i| &world.sessions[i].view);
            let actual = build_workspace_bot_approval_provenance(
                &bot.view,
                sess_ref,
                aid.clone(),
                summary.clone(),
                at,
            );
            if !bot.active {
                assert_eq!(
                    actual,
                    Err(WorkspaceBotRefusal::BotNotActive {
                        bot_id: bot.bot_id.clone(),
                        state: WorkspaceBotState::Revoked,
                    })
                );
                bump(&reach.approval_refused_revoked_bot);
            } else if let Some(i) = s_idx {
                let sess = &world.sessions[i];
                if sess.owner_bot_idx != chosen_bot_idx {
                    assert_eq!(
                        actual,
                        Err(WorkspaceBotRefusal::BotSessionNotOwnedByBot {
                            bot_id: bot.bot_id.clone(),
                            bot_session_id: sess.bot_session_id.clone(),
                        })
                    );
                    bump(&reach.approval_refused_foreign_session);
                } else if !sess.active {
                    assert_eq!(
                        actual,
                        Err(WorkspaceBotRefusal::BotSessionNotActive {
                            bot_session_id: sess.bot_session_id.clone(),
                            state: BotInternalSessionState::Ended,
                        })
                    );
                    bump(&reach.approval_refused_ended_session);
                } else {
                    let view = actual.unwrap();
                    assert_approval_matches_oracle(
                        &view,
                        &aid,
                        bot,
                        Some(&sess.bot_session_id),
                        &summary,
                        at,
                    );
                    bump(&reach.approval_ok_with_session);
                }
            } else {
                let view = actual.unwrap();
                assert_approval_matches_oracle(&view, &aid, bot, None, &summary, at);
                bump(&reach.approval_ok_without_session);
            }
        }
    }
}

fn step_checkpoints(tc: &hegel::TestCase, reach: &BotReach, world: &BotWorld) {
    if world.bots.is_empty() {
        return;
    }
    let bot_idx = usize::from(
        tc.draw(gs::integers::<u8>().max_value(u8::try_from(world.bots.len() - 1).unwrap())),
    );
    let bot = &world.bots[bot_idx];
    let home = bot.home_ws_idx;
    let peer =
        usize::from(tc.draw(gs::integers::<u8>().max_value(u8::try_from(WORKSPACES - 1).unwrap())));
    let bot_state = if bot.active {
        WorkspaceBotState::Active
    } else {
        WorkspaceBotState::Revoked
    };
    let bilat = world.bilateral(home, peer);

    // Home/peer workspace access + CP1
    let access = admit_workspace_bot_workspace_access(&WorkspaceBotWorkspaceAccessCheck {
        bot_home_workspace_id: ws(home),
        bot_state,
        target_workspace_id: ws(peer),
        bilateral_state: bilat.to_prod(),
    });
    let cp1 = admit_workspace_bot_direct_send(&WorkspaceBotDirectSendCheck {
        bot_home_workspace_id: ws(home),
        bot_state,
        peer_workspace_id: ws(peer),
        peer_allowance: MachineWorkspaceAllowance::Active,
        bilateral_state: bilat.to_prod(),
    });
    assert_eq!(access, cp1);
    if !bot.active {
        assert_eq!(
            cp1,
            DirectSendEnqueueDecision::Refused(
                DirectSendEnqueueRefusal::SenderWorkspaceAllowanceWithdrawn
            )
        );
        if home == peer {
            bump(&reach.access_home_revoked_refused);
        } else if bilat == OracleBilateral::Active {
            bump(&reach.cp1_cross_revoked_bot_refused_while_bilateral_active);
        }
    } else if home == peer {
        assert_eq!(cp1, DirectSendEnqueueDecision::Admitted);
        bump(&reach.access_home_active_ok);
    } else if bilat == OracleBilateral::Active {
        assert_eq!(cp1, DirectSendEnqueueDecision::Admitted);
        bump(&reach.cp1_cross_active_ok);
    } else {
        assert_eq!(
            cp1,
            DirectSendEnqueueDecision::Refused(
                DirectSendEnqueueRefusal::BilateralCollaborationInactive {
                    state: bilat.to_prod(),
                }
            )
        );
        bump(&reach.cp1_cross_inactive_bilateral_refused);
    }

    // CP2 notice fanout from peer -> bot home
    let invited = world.invitations.contains(&(peer, home));
    let resource = match tc.draw(gs::integers::<u8>().max_value(3)) {
        0 => WorkspaceResourceVisibility::InternalProject,
        1 => WorkspaceResourceVisibility::InternalWorkLog,
        _ => WorkspaceResourceVisibility::Thread {
            thread_id: thread_id(peer),
            invited_to_recipient_workspace: invited,
        },
    };
    let cp2 = admit_workspace_bot_notice_fanout(&WorkspaceBotNoticeCheck {
        source_workspace_id: ws(peer),
        bot_home_workspace_id: ws(home),
        bot_state,
        bilateral_state: bilat.to_prod(),
        resource: resource.clone(),
    });
    if !bot.active {
        assert_eq!(
            cp2,
            WorkspaceDrainNoticeDecision::Skip(
                WorkspaceDrainNoticeSkip::RecipientWorkspaceAllowanceWithdrawn
            )
        );
        if home != peer && bilat == OracleBilateral::Active && invited {
            bump(&reach.cp2_cross_revoked_bot_refused_while_active);
        }
    } else if home == peer {
        assert_eq!(cp2, WorkspaceDrainNoticeDecision::Fanout);
    } else {
        match resource {
            WorkspaceResourceVisibility::InternalProject => {
                assert_eq!(
                    cp2,
                    WorkspaceDrainNoticeDecision::Skip(
                        WorkspaceDrainNoticeSkip::InternalProjectPrivate
                    )
                );
                if bilat == OracleBilateral::Active {
                    bump(&reach.cp2_cross_internal_project_refused_while_active);
                }
            }
            WorkspaceResourceVisibility::InternalWorkLog => {
                assert_eq!(
                    cp2,
                    WorkspaceDrainNoticeDecision::Skip(
                        WorkspaceDrainNoticeSkip::InternalWorkLogPrivate
                    )
                );
                if bilat == OracleBilateral::Active {
                    bump(&reach.cp2_cross_internal_worklog_refused_while_active);
                }
            }
            WorkspaceResourceVisibility::Thread {
                thread_id: tid,
                invited_to_recipient_workspace: false,
            } => {
                assert_eq!(
                    cp2,
                    WorkspaceDrainNoticeDecision::Skip(
                        WorkspaceDrainNoticeSkip::ThreadNotInvitedToWorkspace { thread_id: tid }
                    )
                );
                if bilat == OracleBilateral::Active {
                    bump(&reach.cp2_cross_uninvited_thread_refused_while_active);
                }
            }
            WorkspaceResourceVisibility::Thread {
                invited_to_recipient_workspace: true,
                ..
            } => {
                if bilat == OracleBilateral::Active {
                    assert_eq!(cp2, WorkspaceDrainNoticeDecision::Fanout);
                    bump(&reach.cp2_cross_invited_thread_ok);
                } else {
                    assert_eq!(
                        cp2,
                        WorkspaceDrainNoticeDecision::Skip(
                            WorkspaceDrainNoticeSkip::BilateralCollaborationInactive {
                                state: bilat.to_prod(),
                            }
                        )
                    );
                }
            }
        }
    }

    // CP3 mail delivery from peer -> bot home
    let is_dm = tc.draw(gs::booleans());
    let scope = if is_dm {
        MailDeliveryScope::DirectMessage
    } else {
        MailDeliveryScope::SharedThreadNotice {
            thread_id: thread_id(peer),
            invitation_still_active: invited,
        }
    };
    let cp3 = admit_workspace_bot_mail_delivery(&WorkspaceBotMailDeliveryCheck {
        origin_workspace_id: ws(peer),
        bot_home_workspace_id: ws(home),
        bot_state,
        bilateral_state: bilat.to_prod(),
        scope,
    });
    if !bot.active {
        assert_eq!(
            cp3,
            MailDeliveryDecision::Block(MailDeliveryBlock::RecipientWorkspaceAllowanceWithdrawn)
        );
        if home != peer && bilat == OracleBilateral::Active {
            bump(&reach.cp3_cross_bot_revoked_blocked);
        }
    } else if home == peer {
        assert_eq!(cp3, MailDeliveryDecision::Deliver);
    } else if bilat != OracleBilateral::Active {
        assert_eq!(
            cp3,
            MailDeliveryDecision::Block(MailDeliveryBlock::BilateralCollaborationInactive {
                state: bilat.to_prod(),
            })
        );
        if bilat == OracleBilateral::Revoked {
            bump(&reach.cp3_cross_bilateral_revoked_blocked);
        }
    } else if is_dm {
        assert_eq!(cp3, MailDeliveryDecision::Deliver);
        bump(&reach.cp3_cross_dm_delivered);
    } else if invited {
        assert_eq!(cp3, MailDeliveryDecision::Deliver);
        bump(&reach.cp3_cross_shared_thread_delivered);
    } else {
        assert_eq!(
            cp3,
            MailDeliveryDecision::Block(MailDeliveryBlock::SharedThreadInvitationRevoked {
                thread_id: thread_id(peer),
            })
        );
        if world.ever_invited.contains(&(peer, home)) {
            bump(&reach.cp3_cross_invitation_revoked_blocked);
        } else {
            bump(&reach.cp3_cross_never_invited_blocked);
        }
    }
}

#[test]
fn hegel_workspace_bot_registration_sessions_checkpoints_and_provenance() {
    let reach = BotReach::default();

    hegel::Hegel::new(|tc: hegel::TestCase| {
        let mut world = BotWorld::new();
        let steps = tc.draw(gs::integers::<u8>().min_value(45).max_value(75));
        for _ in 0..steps {
            match tc.draw(gs::integers::<u8>().max_value(9)) {
                0 | 1 => step_register(&tc, &reach, &mut world),
                2 => step_revoke(&tc, &reach, &mut world),
                3..=5 => step_session_and_approval(&tc, &reach, &mut world),
                6 => {
                    let a = usize::from(tc.draw(gs::integers::<u8>().max_value(2)));
                    let b = (a + 1 + usize::from(tc.draw(gs::integers::<u8>().max_value(1))))
                        % WORKSPACES;
                    let key = ordered_pair(a, b);
                    let cur = world
                        .bilaterals
                        .get(&key)
                        .copied()
                        .unwrap_or(OracleBilateral::Absent);
                    let next = match cur {
                        OracleBilateral::Absent => OracleBilateral::Proposed,
                        OracleBilateral::Proposed => OracleBilateral::Active,
                        OracleBilateral::Active => {
                            if tc.draw(gs::integers::<u8>().max_value(3)) == 0 {
                                OracleBilateral::Revoked
                            } else {
                                OracleBilateral::Active
                            }
                        }
                        OracleBilateral::Revoked => OracleBilateral::Revoked,
                    };
                    world.bilaterals.insert(key, next);
                }
                7 => {
                    let active_inv: Vec<(usize, usize)> =
                        world.invitations.iter().copied().collect();
                    if !active_inv.is_empty() && tc.draw(gs::booleans()) {
                        let pick = usize::from(
                            tc.draw(
                                gs::integers::<u8>()
                                    .max_value(u8::try_from(active_inv.len() - 1).unwrap()),
                            ),
                        );
                        world.invitations.remove(&active_inv[pick]);
                    } else {
                        let active_pairs: Vec<(usize, usize)> = world
                            .bilaterals
                            .iter()
                            .filter(|(_, st)| **st == OracleBilateral::Active)
                            .flat_map(|((x, y), _)| [(*x, *y), (*y, *x)])
                            .collect();
                        if !active_pairs.is_empty() {
                            let pick = usize::from(
                                tc.draw(
                                    gs::integers::<u8>()
                                        .max_value(u8::try_from(active_pairs.len() - 1).unwrap()),
                                ),
                            );
                            let pair = active_pairs[pick];
                            if !world.invitations.remove(&pair) {
                                world.invitations.insert(pair);
                                world.ever_invited.insert(pair);
                            }
                        }
                    }
                }
                _ => step_checkpoints(&tc, &reach, &world),
            }
        }
    })
    .settings(hegel::Settings::new().test_cases(CAMPAIGN_CASES))
    .run();

    reach.assert_all_hit(CAMPAIGN_CASES);
}
