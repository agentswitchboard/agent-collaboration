//! Independent pure spec oracle state & full-record view assertions for `switchboard_bot_pbt_test`.
use crate::fixtures::id;
use crate::workspace_collaboration_checkpoints::BilateralCollaborationStatus;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use workspace_model::switchboard_bot_wire::{
    ApprovalOriginKind, BotApprovalProvenanceView, BotApprovalState, BotInternalSessionState,
    BotInternalSessionView, SwitchboardBotHarnessKind, SwitchboardBotState, SwitchboardBotView,
};
use workspace_model::workspace_collaboration_wire::{
    CollaborationCaller, SessionRef, WorkspaceCollaborationState,
};
use workspace_model::{
    ApprovalRequestId, BotSessionId, PersonId, PostText, ResourceName, SwitchboardBotId, ThreadId,
    Timestamp, WorkspaceId,
};

pub(super) const WORKSPACES: usize = 3;

pub(super) fn ws(idx: usize) -> WorkspaceId {
    id(u32::try_from(idx + 1).unwrap())
}

pub(super) fn thread_id(idx: usize) -> ThreadId {
    id(u32::try_from(100 + idx).unwrap())
}

pub(super) fn person_id(idx: usize) -> PersonId {
    id(u32::try_from(200 + idx).unwrap())
}

pub(super) fn make_caller(is_person: bool, person_idx: usize) -> CollaborationCaller {
    if is_person {
        CollaborationCaller::Person {
            person_id: person_id(person_idx),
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

pub(super) fn ts(step: u32) -> Timestamp {
    let hours = 10 + (step / 3600) % 10;
    let mins = (step / 60) % 60;
    let secs = step % 60;
    format!("2026-12-03T{hours:02}:{mins:02}:{secs:02}Z")
        .parse()
        .unwrap()
}

pub(super) fn bot_name(n: u32) -> ResourceName {
    format!("Bot {n}").try_into().unwrap()
}

pub(super) fn approval_summary(n: u32) -> PostText {
    format!("Approve action {n}").try_into().unwrap()
}

pub(super) fn ordered_pair(a: usize, b: usize) -> (usize, usize) {
    if a < b { (a, b) } else { (b, a) }
}

pub(super) fn bump(counter: &AtomicUsize) {
    counter.fetch_add(1, Ordering::Relaxed);
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum OracleBilateral {
    Absent,
    Proposed,
    Active,
    Revoked,
}

impl OracleBilateral {
    pub(super) fn to_prod(self) -> BilateralCollaborationStatus {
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
pub(super) struct OracleBot {
    pub(super) view: SwitchboardBotView,
    pub(super) bot_id: SwitchboardBotId,
    pub(super) home_ws_idx: usize,
    pub(super) display_name: ResourceName,
    pub(super) harness_kind: SwitchboardBotHarnessKind,
    pub(super) registered_by: PersonId,
    pub(super) revoked_by: Option<PersonId>,
    pub(super) revoked_at: Option<Timestamp>,
    pub(super) created_at: Timestamp,
    pub(super) updated_at: Timestamp,
    pub(super) active: bool,
}

impl OracleBot {
    pub(super) fn assert_matches_view(&self, actual: &SwitchboardBotView) {
        assert_eq!(actual.bot_id(), &self.bot_id);
        assert_eq!(actual.workspace_id(), &ws(self.home_ws_idx));
        assert_eq!(actual.display_name(), &self.display_name);
        assert_eq!(actual.harness_kind(), self.harness_kind);
        assert_eq!(
            actual.state(),
            if self.active {
                SwitchboardBotState::Active
            } else {
                SwitchboardBotState::Revoked
            }
        );
        assert_eq!(actual.registered_by_person_id(), &self.registered_by);
        assert_eq!(actual.revoked_by_person_id(), self.revoked_by.as_ref());
        assert_eq!(actual.revoked_at(), self.revoked_at);
        assert_eq!(actual.created_at(), self.created_at);
        assert_eq!(actual.updated_at(), self.updated_at);
    }
}

#[derive(Clone)]
pub(super) struct OracleSession {
    pub(super) view: BotInternalSessionView,
    pub(super) bot_session_id: BotSessionId,
    pub(super) owner_bot_idx: usize,
    pub(super) bot_id: SwitchboardBotId,
    pub(super) home_ws_idx: usize,
    pub(super) started_at: Timestamp,
    pub(super) ended_at: Option<Timestamp>,
    pub(super) created_at: Timestamp,
    pub(super) updated_at: Timestamp,
    pub(super) active: bool,
}

impl OracleSession {
    pub(super) fn assert_matches_view(&self, actual: &BotInternalSessionView) {
        assert_eq!(actual.bot_session_id(), &self.bot_session_id);
        assert_eq!(actual.bot_id(), &self.bot_id);
        assert_eq!(actual.workspace_id(), &ws(self.home_ws_idx));
        assert_eq!(
            actual.state(),
            if self.active {
                BotInternalSessionState::Active
            } else {
                BotInternalSessionState::Ended
            }
        );
        assert_eq!(actual.started_at(), self.started_at);
        assert_eq!(actual.ended_at(), self.ended_at);
        assert_eq!(actual.created_at(), self.created_at);
        assert_eq!(actual.updated_at(), self.updated_at);
    }
}

pub(super) fn assert_approval_matches_oracle(
    actual: &BotApprovalProvenanceView,
    approval_request_id: &ApprovalRequestId,
    bot: &OracleBot,
    session_id: Option<&BotSessionId>,
    summary: &PostText,
    at: Timestamp,
) {
    assert_eq!(actual.approval_request_id(), approval_request_id);
    assert_eq!(actual.bot_id(), &bot.bot_id);
    assert_eq!(actual.bot_session_id(), session_id);
    assert_eq!(actual.origin_kind(), ApprovalOriginKind::SwitchboardBot);
    assert_eq!(actual.workspace_id(), &ws(bot.home_ws_idx));
    assert_eq!(actual.machine_id(), None);
    assert_eq!(actual.summary(), summary);
    assert_eq!(actual.state(), BotApprovalState::Waiting);
    assert_eq!(actual.created_at(), at);
    assert_eq!(actual.updated_at(), at);
}

pub(super) struct BotWorld {
    pub(super) bots: Vec<OracleBot>,
    pub(super) sessions: Vec<OracleSession>,
    pub(super) bilaterals: BTreeMap<(usize, usize), OracleBilateral>,
    pub(super) invitations: BTreeSet<(usize, usize)>,
    pub(super) ever_invited: BTreeSet<(usize, usize)>,
    next_id: u32,
    pub(super) step: u32,
}

impl BotWorld {
    pub(super) fn new() -> Self {
        Self {
            bots: Vec::new(),
            sessions: Vec::new(),
            bilaterals: BTreeMap::new(),
            invitations: BTreeSet::new(),
            ever_invited: BTreeSet::new(),
            next_id: 1000,
            step: 0,
        }
    }

    pub(super) fn alloc(&mut self) -> u32 {
        let current = self.next_id;
        self.next_id += 1;
        current
    }

    pub(super) fn tick(&mut self) -> Timestamp {
        self.step += 1;
        ts(self.step)
    }

    pub(super) fn bilateral(&self, a: usize, b: usize) -> OracleBilateral {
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
pub(super) struct BotReach {
    pub(super) reg_pi_durable_ok: AtomicUsize,
    pub(super) reg_oss_harness_ok: AtomicUsize,
    pub(super) reg_refused_non_person: AtomicUsize,
    pub(super) reg_refused_external_webhook: AtomicUsize,
    pub(super) reg_refused_zero_ws: AtomicUsize,
    pub(super) reg_refused_multi_ws: AtomicUsize,
    pub(super) revoke_ok: AtomicUsize,
    pub(super) revoke_already_revoked: AtomicUsize,
    pub(super) revoke_non_person: AtomicUsize,
    pub(super) session_start_ok: AtomicUsize,
    pub(super) session_start_bot_revoked: AtomicUsize,
    pub(super) session_end_ok: AtomicUsize,
    pub(super) session_end_foreign_bot: AtomicUsize,
    pub(super) session_end_already_ended: AtomicUsize,
    pub(super) approval_ok_with_session: AtomicUsize,
    pub(super) approval_ok_without_session: AtomicUsize,
    pub(super) approval_refused_revoked_bot: AtomicUsize,
    pub(super) approval_refused_foreign_session: AtomicUsize,
    pub(super) approval_refused_ended_session: AtomicUsize,
    pub(super) access_home_active_ok: AtomicUsize,
    pub(super) access_home_revoked_refused: AtomicUsize,
    pub(super) cp1_cross_active_ok: AtomicUsize,
    pub(super) cp1_cross_inactive_bilateral_refused: AtomicUsize,
    pub(super) cp1_cross_revoked_bot_refused_while_bilateral_active: AtomicUsize,
    pub(super) cp2_cross_invited_thread_ok: AtomicUsize,
    pub(super) cp2_cross_internal_project_refused_while_active: AtomicUsize,
    pub(super) cp2_cross_internal_worklog_refused_while_active: AtomicUsize,
    pub(super) cp2_cross_uninvited_thread_refused_while_active: AtomicUsize,
    pub(super) cp2_cross_revoked_bot_refused_while_active: AtomicUsize,
    pub(super) cp3_cross_dm_delivered: AtomicUsize,
    pub(super) cp3_cross_shared_thread_delivered: AtomicUsize,
    pub(super) cp3_cross_bilateral_revoked_blocked: AtomicUsize,
    pub(super) cp3_cross_bot_revoked_blocked: AtomicUsize,
    pub(super) cp3_cross_invitation_revoked_blocked: AtomicUsize,
    pub(super) cp3_cross_never_invited_blocked: AtomicUsize,
}

impl BotReach {
    pub(super) fn assert_all_hit(&self, campaign_cases: u64) {
        let floors: [(&str, &AtomicUsize); 35] = [
            ("reg_pi_durable_ok", &self.reg_pi_durable_ok),
            ("reg_oss_harness_ok", &self.reg_oss_harness_ok),
            ("reg_refused_non_person", &self.reg_refused_non_person),
            (
                "reg_refused_external_webhook",
                &self.reg_refused_external_webhook,
            ),
            ("reg_refused_zero_ws", &self.reg_refused_zero_ws),
            ("reg_refused_multi_ws", &self.reg_refused_multi_ws),
            ("revoke_ok", &self.revoke_ok),
            ("revoke_already_revoked", &self.revoke_already_revoked),
            ("revoke_non_person", &self.revoke_non_person),
            ("session_start_ok", &self.session_start_ok),
            ("session_start_bot_revoked", &self.session_start_bot_revoked),
            ("session_end_ok", &self.session_end_ok),
            ("session_end_foreign_bot", &self.session_end_foreign_bot),
            ("session_end_already_ended", &self.session_end_already_ended),
            ("approval_ok_with_session", &self.approval_ok_with_session),
            (
                "approval_ok_without_session",
                &self.approval_ok_without_session,
            ),
            (
                "approval_refused_revoked_bot",
                &self.approval_refused_revoked_bot,
            ),
            (
                "approval_refused_foreign_session",
                &self.approval_refused_foreign_session,
            ),
            (
                "approval_refused_ended_session",
                &self.approval_refused_ended_session,
            ),
            ("access_home_active_ok", &self.access_home_active_ok),
            (
                "access_home_revoked_refused",
                &self.access_home_revoked_refused,
            ),
            ("cp1_cross_active_ok", &self.cp1_cross_active_ok),
            (
                "cp1_cross_inactive_bilateral_refused",
                &self.cp1_cross_inactive_bilateral_refused,
            ),
            (
                "cp1_cross_revoked_bot_refused_while_bilateral_active",
                &self.cp1_cross_revoked_bot_refused_while_bilateral_active,
            ),
            (
                "cp2_cross_invited_thread_ok",
                &self.cp2_cross_invited_thread_ok,
            ),
            (
                "cp2_cross_internal_project_refused_while_active",
                &self.cp2_cross_internal_project_refused_while_active,
            ),
            (
                "cp2_cross_internal_worklog_refused_while_active",
                &self.cp2_cross_internal_worklog_refused_while_active,
            ),
            (
                "cp2_cross_uninvited_thread_refused_while_active",
                &self.cp2_cross_uninvited_thread_refused_while_active,
            ),
            (
                "cp2_cross_revoked_bot_refused_while_active",
                &self.cp2_cross_revoked_bot_refused_while_active,
            ),
            ("cp3_cross_dm_delivered", &self.cp3_cross_dm_delivered),
            (
                "cp3_cross_shared_thread_delivered",
                &self.cp3_cross_shared_thread_delivered,
            ),
            (
                "cp3_cross_bilateral_revoked_blocked",
                &self.cp3_cross_bilateral_revoked_blocked,
            ),
            (
                "cp3_cross_bot_revoked_blocked",
                &self.cp3_cross_bot_revoked_blocked,
            ),
            (
                "cp3_cross_invitation_revoked_blocked",
                &self.cp3_cross_invitation_revoked_blocked,
            ),
            (
                "cp3_cross_never_invited_blocked",
                &self.cp3_cross_never_invited_blocked,
            ),
        ];
        for (label, counter) in floors {
            assert!(
                counter.load(Ordering::Relaxed) > 0,
                "Hegel campaign must hit cell {label} at least once across {campaign_cases} sequences"
            );
        }
    }
}
