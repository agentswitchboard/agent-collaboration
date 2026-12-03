//! Tier 2 Hegel property campaign (`hegeltest = "=0.52.6"`, 320 stateful sequences):
//! Switchboard bot single-home registration (`0`, `1`, `2+` workspaces; internal vs external
//! webhook harnesses; person vs session caller), isolated internal session lifecycle, shared
//! home-workspace & bilateral `W <-> W2` 3-checkpoint enforcement (bot revocation vs bilateral
//! revocation vs private resources), and workspace-anchored approval provenance (`origin_kind =
//! switchboard_bot`, `machine_id = None`).
//!
//! Expected outcomes are computed by an independent pure spec oracle inside this module without
//! importing any production helper; every branch counter is asserted `> 0` across 320 sequences.
use crate::fixtures::id;
use crate::switchboard_bot_rules::{
    SwitchboardBotDirectSendCheck, SwitchboardBotMailDeliveryCheck, SwitchboardBotNoticeCheck,
    SwitchboardBotWorkspaceAccessCheck, ValidatedBotRegistration,
    admit_switchboard_bot_direct_send, admit_switchboard_bot_mail_delivery,
    admit_switchboard_bot_notice_fanout, admit_switchboard_bot_workspace_access,
    apply_switchboard_bot_revocation, build_registered_switchboard_bot,
    build_switchboard_bot_approval_provenance, end_switchboard_bot_internal_session,
    start_switchboard_bot_internal_session, validate_switchboard_bot_registration,
};
use crate::workspace_collaboration_checkpoints::{
    BilateralCollaborationStatus, DirectSendEnqueueDecision, DirectSendEnqueueRefusal,
    MachineWorkspaceAllowance, MailDeliveryBlock, MailDeliveryDecision, MailDeliveryScope,
    WorkspaceDrainNoticeDecision, WorkspaceDrainNoticeSkip, WorkspaceResourceVisibility,
};
use hegel::generators as gs;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use workspace_model::switchboard_bot_wire::{
    ApprovalOriginKind, BotApprovalState, BotHarnessSubmission, BotInternalSessionState,
    BotInternalSessionView, SwitchboardBotHarnessKind, SwitchboardBotRefusal, SwitchboardBotState,
    SwitchboardBotView,
};
use workspace_model::workspace_collaboration_wire::{
    CollaborationCaller, SessionRef, WorkspaceCollaborationState,
};
use workspace_model::{
    ApprovalRequestId, BotSessionId, PersonId, PostText, ResourceName, SwitchboardBotId, ThreadId,
    Timestamp, WorkspaceId,
};

const CAMPAIGN_CASES: u64 = 320;
const WORKSPACES: usize = 3;

fn ws(idx: usize) -> WorkspaceId {
    id(u32::try_from(idx + 1).unwrap())
}

fn thread_id(idx: usize) -> ThreadId {
    id(u32::try_from(100 + idx).unwrap())
}

fn person_id(idx: usize) -> PersonId {
    id(u32::try_from(200 + idx).unwrap())
}

fn make_caller(is_person: bool, person_idx: usize) -> CollaborationCaller {
    if is_person {
        CollaborationCaller::Person {
            person_id: person_idx_id(person_idx),
        }
    } else {
        CollaborationCaller::Session {
            session: SessionRef {
                machine_id: id(900),
                session_id: "codex/bot-pbt".parse().unwrap(),
            },
        }
    }
}

fn person_idx_id(idx: usize) -> PersonId {
    person_id(idx)
}

fn ts(step: u32) -> Timestamp {
    let hours = 10 + (step / 3600) % 10;
    let mins = (step / 60) % 60;
    let secs = step % 60;
    format!("2026-12-03T{hours:02}:{mins:02}:{secs:02}Z")
        .parse()
        .unwrap()
}

fn bot_name(n: u32) -> ResourceName {
    format!("Bot {n}").try_into().unwrap()
}

fn approval_summary(n: u32) -> PostText {
    format!("Approve action {n}").try_into().unwrap()
}

fn ordered_pair(a: usize, b: usize) -> (usize, usize) {
    if a < b { (a, b) } else { (b, a) }
}

fn bump(counter: &AtomicUsize) {
    counter.fetch_add(1, Ordering::Relaxed);
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum OracleBilateral {
    Absent,
    Proposed,
    Active,
    Revoked,
}

impl OracleBilateral {
    fn to_prod(self) -> BilateralCollaborationStatus {
        match self {
            Self::Absent => BilateralCollaborationStatus::Absent,
            Self::Proposed => {
                BilateralCollaborationStatus::State(WorkspaceCollaborationState::Proposed)
            }
            Self::Active => {
                BilateralCollaborationStatus::State(WorkspaceCollaborationState::Active)
            }
            Self::Revoked => {
                BilateralCollaborationStatus::State(WorkspaceCollaborationState::Revoked)
            }
        }
    }
}

#[derive(Clone)]
struct OracleBot {
    view: SwitchboardBotView,
    home_ws_idx: usize,
    active: bool,
}

#[derive(Clone)]
struct OracleSession {
    view: BotInternalSessionView,
    owner_bot_idx: usize,
    active: bool,
}

struct BotWorld {
    bots: Vec<OracleBot>,
    sessions: Vec<OracleSession>,
    bilaterals: BTreeMap<(usize, usize), OracleBilateral>,
    invitations: BTreeSet<(usize, usize)>,
    next_id: u32,
    step: u32,
}

impl BotWorld {
    fn new() -> Self {
        Self {
            bots: Vec::new(),
            sessions: Vec::new(),
            bilaterals: BTreeMap::new(),
            invitations: BTreeSet::new(),
            next_id: 1000,
            step: 0,
        }
    }

    fn alloc(&mut self) -> u32 {
        let current = self.next_id;
        self.next_id += 1;
        current
    }

    fn tick(&mut self) -> Timestamp {
        self.step += 1;
        ts(self.step)
    }

    fn bilateral(&self, a: usize, b: usize) -> OracleBilateral {
        if a == b {
            OracleBilateral::Absent
        } else {
            self.bilaterals
                .get(&ordered_pair(a, b))
                .copied()
                .unwrap_or(OracleBilateral::Absent)
        }
    }
}

#[derive(Default)]
struct BotReach {
    reg_pi_durable_ok: AtomicUsize,
    reg_oss_harness_ok: AtomicUsize,
    reg_refused_non_person: AtomicUsize,
    reg_refused_external_webhook: AtomicUsize,
    reg_refused_zero_ws: AtomicUsize,
    reg_refused_multi_ws: AtomicUsize,
    revoke_ok: AtomicUsize,
    revoke_already_revoked: AtomicUsize,
    session_start_ok: AtomicUsize,
    session_start_bot_revoked: AtomicUsize,
    session_end_ok: AtomicUsize,
    session_end_foreign_bot: AtomicUsize,
    session_end_already_ended: AtomicUsize,
    approval_ok_with_session: AtomicUsize,
    approval_ok_without_session: AtomicUsize,
    approval_refused_revoked_bot: AtomicUsize,
    approval_refused_foreign_session: AtomicUsize,
    approval_refused_ended_session: AtomicUsize,
    access_home_active_ok: AtomicUsize,
    access_home_revoked_refused: AtomicUsize,
    cp1_cross_active_ok: AtomicUsize,
    cp1_cross_inactive_bilateral_refused: AtomicUsize,
    cp1_cross_revoked_bot_refused_while_bilateral_active: AtomicUsize,
    cp2_cross_invited_thread_ok: AtomicUsize,
    cp2_cross_internal_project_refused_while_active: AtomicUsize,
    cp2_cross_internal_worklog_refused_while_active: AtomicUsize,
    cp2_cross_uninvited_thread_refused_while_active: AtomicUsize,
    cp2_cross_revoked_bot_refused_while_active: AtomicUsize,
    cp3_cross_dm_delivered: AtomicUsize,
    cp3_cross_shared_thread_delivered: AtomicUsize,
    cp3_cross_bilateral_revoked_blocked: AtomicUsize,
    cp3_cross_bot_revoked_blocked: AtomicUsize,
    cp3_cross_invitation_revoked_blocked: AtomicUsize,
}

fn step_register(tc: &hegel::TestCase, reach: &BotReach, world: &mut BotWorld) {
    let is_person = tc.draw(gs::integers::<u8>().max_value(4)) != 0;
    let person_idx = usize::from(tc.draw(gs::integers::<u8>().max_value(2)));
    let caller = make_caller(is_person, person_idx);
    let harness = match tc.draw(gs::integers::<u8>().max_value(2)) {
        0 => BotHarnessSubmission::PiDurable,
        1 => BotHarnessSubmission::OssHarness,
        _ => BotHarnessSubmission::ExternalWebhook,
    };
    let ws_count = usize::from(tc.draw(gs::integers::<u8>().max_value(3)));
    let home_workspaces: Vec<WorkspaceId> = (0..ws_count)
        .map(|i| {
            let idx = (usize::from(tc.draw(gs::integers::<u8>().max_value(2))) + i) % WORKSPACES;
            ws(idx)
        })
        .collect();
    let actual = validate_switchboard_bot_registration(&caller, &home_workspaces, harness);
    if !is_person {
        assert_eq!(actual, Err(SwitchboardBotRefusal::PersonCallerRequired {}));
        bump(&reach.reg_refused_non_person);
    } else if ws_count == 0 {
        match harness {
            BotHarnessSubmission::ExternalWebhook => {
                assert_eq!(
                    actual,
                    Err(SwitchboardBotRefusal::ExternalWebhookBotNotAllowed {})
                );
                bump(&reach.reg_refused_external_webhook);
            }
            BotHarnessSubmission::PiDurable | BotHarnessSubmission::OssHarness => {
                assert_eq!(actual, Err(SwitchboardBotRefusal::HomeWorkspaceRequired {}));
                bump(&reach.reg_refused_zero_ws);
            }
        }
    } else if ws_count >= 2 {
        match harness {
            BotHarnessSubmission::ExternalWebhook => {
                assert_eq!(
                    actual,
                    Err(SwitchboardBotRefusal::ExternalWebhookBotNotAllowed {})
                );
                bump(&reach.reg_refused_external_webhook);
            }
            BotHarnessSubmission::PiDurable | BotHarnessSubmission::OssHarness => {
                assert_eq!(
                    actual,
                    Err(SwitchboardBotRefusal::MultipleHomeWorkspacesNotAllowed {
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
                SwitchboardBotHarnessKind::PiDurable
            }
            BotHarnessSubmission::OssHarness => {
                bump(&reach.reg_oss_harness_ok);
                SwitchboardBotHarnessKind::OssHarness
            }
            BotHarnessSubmission::ExternalWebhook => {
                assert_eq!(
                    actual,
                    Err(SwitchboardBotRefusal::ExternalWebhookBotNotAllowed {})
                );
                bump(&reach.reg_refused_external_webhook);
                return;
            }
        };
        let validated = actual.unwrap();
        assert_eq!(
            validated,
            ValidatedBotRegistration {
                registered_by_person_id: person_idx_id(person_idx),
                home_workspace_id: home_workspaces[0].clone(),
                harness_kind: expected_harness,
            }
        );
        if world.bots.len() < 4 {
            let home_ws_idx = (0..WORKSPACES)
                .find(|&idx| ws(idx) == home_workspaces[0])
                .unwrap();
            let raw = world.alloc();
            let at = world.tick();
            let bot_id: SwitchboardBotId = id(raw);
            let view = build_registered_switchboard_bot(bot_id, &validated, bot_name(raw), at);
            world.bots.push(OracleBot {
                view,
                home_ws_idx,
                active: true,
            });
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
    let at = world.tick();
    let bot = &mut world.bots[idx];
    let actual = apply_switchboard_bot_revocation(&make_caller(true, 1), &bot.view, at);
    if !bot.active {
        assert_eq!(
            actual,
            Err(SwitchboardBotRefusal::BotAlreadyRevoked {
                bot_id: bot.view.bot_id().clone(),
            })
        );
        bump(&reach.revoke_already_revoked);
    } else {
        let next = actual.unwrap();
        assert_eq!(next.state(), SwitchboardBotState::Revoked);
        bot.view = next;
        bot.active = false;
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
            let actual = start_switchboard_bot_internal_session(&bot.view, sid, at);
            if !bot.active {
                assert_eq!(
                    actual,
                    Err(SwitchboardBotRefusal::BotNotActive {
                        bot_id: bot.view.bot_id().clone(),
                        state: SwitchboardBotState::Revoked,
                    })
                );
                bump(&reach.session_start_bot_revoked);
            } else {
                let view = actual.unwrap();
                assert_eq!(view.state(), BotInternalSessionState::Active);
                if world.sessions.len() < 6 {
                    world.sessions.push(OracleSession {
                        view,
                        owner_bot_idx: bot_idx,
                        active: true,
                    });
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
            let at = world.tick();
            let target_bot_id = world.bots[bot_idx].view.bot_id().clone();
            let sess = &mut world.sessions[s_idx];
            let actual = end_switchboard_bot_internal_session(&target_bot_id, &sess.view, at);
            if sess.owner_bot_idx != bot_idx {
                assert_eq!(
                    actual,
                    Err(SwitchboardBotRefusal::BotSessionNotOwnedByBot {
                        bot_id: target_bot_id,
                        bot_session_id: sess.view.bot_session_id().clone(),
                    })
                );
                bump(&reach.session_end_foreign_bot);
            } else if !sess.active {
                assert_eq!(
                    actual,
                    Err(SwitchboardBotRefusal::BotSessionAlreadyEnded {
                        bot_session_id: sess.view.bot_session_id().clone(),
                    })
                );
                bump(&reach.session_end_already_ended);
            } else {
                let next = actual.unwrap();
                assert_eq!(next.state(), BotInternalSessionState::Ended);
                sess.view = next;
                sess.active = false;
                bump(&reach.session_end_ok);
            }
        }
        _ => {
            let aid: ApprovalRequestId = id(world.alloc());
            let at = world.tick();
            let use_session = !world.sessions.is_empty() && tc.draw(gs::booleans());
            let s_idx = if use_session {
                Some(usize::from(tc.draw(
                    gs::integers::<u8>().max_value(u8::try_from(world.sessions.len() - 1).unwrap()),
                )))
            } else {
                None
            };
            let bot = &world.bots[bot_idx];
            let sess_ref = s_idx.map(|i| &world.sessions[i].view);
            let actual = build_switchboard_bot_approval_provenance(
                &bot.view,
                sess_ref,
                aid,
                approval_summary(world.step),
                at,
            );
            if !bot.active {
                assert_eq!(
                    actual,
                    Err(SwitchboardBotRefusal::BotNotActive {
                        bot_id: bot.view.bot_id().clone(),
                        state: SwitchboardBotState::Revoked,
                    })
                );
                bump(&reach.approval_refused_revoked_bot);
            } else if let Some(i) = s_idx {
                let sess = &world.sessions[i];
                if sess.owner_bot_idx != bot_idx {
                    assert_eq!(
                        actual,
                        Err(SwitchboardBotRefusal::BotSessionNotOwnedByBot {
                            bot_id: bot.view.bot_id().clone(),
                            bot_session_id: sess.view.bot_session_id().clone(),
                        })
                    );
                    bump(&reach.approval_refused_foreign_session);
                } else if !sess.active {
                    assert_eq!(
                        actual,
                        Err(SwitchboardBotRefusal::BotSessionNotActive {
                            bot_session_id: sess.view.bot_session_id().clone(),
                            state: BotInternalSessionState::Ended,
                        })
                    );
                    bump(&reach.approval_refused_ended_session);
                } else {
                    let view = actual.unwrap();
                    assert_eq!(view.origin_kind(), ApprovalOriginKind::SwitchboardBot);
                    assert_eq!(view.workspace_id(), &ws(bot.home_ws_idx));
                    assert_eq!(view.machine_id(), None);
                    assert_eq!(view.state(), BotApprovalState::Waiting);
                    bump(&reach.approval_ok_with_session);
                }
            } else {
                let view = actual.unwrap();
                assert_eq!(view.origin_kind(), ApprovalOriginKind::SwitchboardBot);
                assert_eq!(view.workspace_id(), &ws(bot.home_ws_idx));
                assert_eq!(view.machine_id(), None);
                assert_eq!(view.state(), BotApprovalState::Waiting);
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
        SwitchboardBotState::Active
    } else {
        SwitchboardBotState::Revoked
    };
    let bilat = world.bilateral(home, peer);

    // Home/peer workspace access + CP1
    let access = admit_switchboard_bot_workspace_access(&SwitchboardBotWorkspaceAccessCheck {
        bot_home_workspace_id: ws(home),
        bot_state,
        target_workspace_id: ws(peer),
        bilateral_state: bilat.to_prod(),
    });
    let cp1 = admit_switchboard_bot_direct_send(&SwitchboardBotDirectSendCheck {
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
    let cp2 = admit_switchboard_bot_notice_fanout(&SwitchboardBotNoticeCheck {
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
    let cp3 = admit_switchboard_bot_mail_delivery(&SwitchboardBotMailDeliveryCheck {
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
        bump(&reach.cp3_cross_invitation_revoked_blocked);
    }
}

#[test]
fn hegel_switchboard_bot_registration_sessions_checkpoints_and_provenance() {
    let reach = BotReach::default();

    hegel::Hegel::new(|tc: hegel::TestCase| {
        let mut world = BotWorld::new();
        let steps = tc.draw(gs::integers::<u8>().min_value(35).max_value(65));
        for _ in 0..steps {
            match tc.draw(gs::integers::<u8>().max_value(6)) {
                0 => step_register(&tc, &reach, &mut world),
                1 => step_revoke(&tc, &reach, &mut world),
                2 | 3 => step_session_and_approval(&tc, &reach, &mut world),
                4 => {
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
                            if tc.draw(gs::booleans()) {
                                OracleBilateral::Revoked
                            } else {
                                OracleBilateral::Active
                            }
                        }
                        OracleBilateral::Revoked => OracleBilateral::Revoked,
                    };
                    world.bilaterals.insert(key, next);
                }
                5 => {
                    let a = usize::from(tc.draw(gs::integers::<u8>().max_value(2)));
                    let b = (a + 1 + usize::from(tc.draw(gs::integers::<u8>().max_value(1))))
                        % WORKSPACES;
                    if world.invitations.contains(&(a, b)) {
                        world.invitations.remove(&(a, b));
                    } else if world.bilateral(a, b) == OracleBilateral::Active {
                        world.invitations.insert((a, b));
                    }
                }
                _ => step_checkpoints(&tc, &reach, &world),
            }
        }
    })
    .settings(hegel::Settings::new().test_cases(CAMPAIGN_CASES))
    .run();

    for (label, counter) in [
        ("reg_pi_durable_ok", &reach.reg_pi_durable_ok),
        ("reg_oss_harness_ok", &reach.reg_oss_harness_ok),
        ("reg_refused_non_person", &reach.reg_refused_non_person),
        (
            "reg_refused_external_webhook",
            &reach.reg_refused_external_webhook,
        ),
        ("reg_refused_zero_ws", &reach.reg_refused_zero_ws),
        ("reg_refused_multi_ws", &reach.reg_refused_multi_ws),
        ("revoke_ok", &reach.revoke_ok),
        ("revoke_already_revoked", &reach.revoke_already_revoked),
        ("session_start_ok", &reach.session_start_ok),
        (
            "session_start_bot_revoked",
            &reach.session_start_bot_revoked,
        ),
        ("session_end_ok", &reach.session_end_ok),
        ("session_end_foreign_bot", &reach.session_end_foreign_bot),
        (
            "session_end_already_ended",
            &reach.session_end_already_ended,
        ),
        ("approval_ok_with_session", &reach.approval_ok_with_session),
        (
            "approval_ok_without_session",
            &reach.approval_ok_without_session,
        ),
        (
            "approval_refused_revoked_bot",
            &reach.approval_refused_revoked_bot,
        ),
        (
            "approval_refused_foreign_session",
            &reach.approval_refused_foreign_session,
        ),
        (
            "approval_refused_ended_session",
            &reach.approval_refused_ended_session,
        ),
        ("access_home_active_ok", &reach.access_home_active_ok),
        (
            "access_home_revoked_refused",
            &reach.access_home_revoked_refused,
        ),
        ("cp1_cross_active_ok", &reach.cp1_cross_active_ok),
        (
            "cp1_cross_inactive_bilateral_refused",
            &reach.cp1_cross_inactive_bilateral_refused,
        ),
        (
            "cp1_cross_revoked_bot_refused_while_bilateral_active",
            &reach.cp1_cross_revoked_bot_refused_while_bilateral_active,
        ),
        (
            "cp2_cross_invited_thread_ok",
            &reach.cp2_cross_invited_thread_ok,
        ),
        (
            "cp2_cross_internal_project_refused_while_active",
            &reach.cp2_cross_internal_project_refused_while_active,
        ),
        (
            "cp2_cross_internal_worklog_refused_while_active",
            &reach.cp2_cross_internal_worklog_refused_while_active,
        ),
        (
            "cp2_cross_uninvited_thread_refused_while_active",
            &reach.cp2_cross_uninvited_thread_refused_while_active,
        ),
        (
            "cp2_cross_revoked_bot_refused_while_active",
            &reach.cp2_cross_revoked_bot_refused_while_active,
        ),
        ("cp3_cross_dm_delivered", &reach.cp3_cross_dm_delivered),
        (
            "cp3_cross_shared_thread_delivered",
            &reach.cp3_cross_shared_thread_delivered,
        ),
        (
            "cp3_cross_bilateral_revoked_blocked",
            &reach.cp3_cross_bilateral_revoked_blocked,
        ),
        (
            "cp3_cross_bot_revoked_blocked",
            &reach.cp3_cross_bot_revoked_blocked,
        ),
        (
            "cp3_cross_invitation_revoked_blocked",
            &reach.cp3_cross_invitation_revoked_blocked,
        ),
    ] {
        assert!(
            counter.load(Ordering::Relaxed) > 0,
            "Hegel campaign must hit cell {label} at least once across {CAMPAIGN_CASES} sequences"
        );
    }
}
