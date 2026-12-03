//! Tier 2 Hegel property campaign 2 (`hegeltest = "=0.52.6"`): multi-workspace three-checkpoint
//! admission predicates, private-by-default isolation, shared-thread invitations, and in-flight
//! revocation isolation (withdrawing ONLY allowance or ONLY bilateral collaboration).
//!
//! Expected outcomes are computed by an independent pure spec oracle inside this module without
//! calling any production decision helper; every branch counter is asserted `> 0` across 320 sequences.
use crate::fixtures::id;
use crate::workspace_collaboration_checkpoints::{
    BilateralCollaborationStatus, DirectSendEnqueueCheck, DirectSendEnqueueDecision,
    DirectSendEnqueueRefusal, MachineWorkspaceAllowance, MailDeliveryBlock, MailDeliveryCheck,
    MailDeliveryDecision, MailDeliveryScope, SharedThreadInvitationCheck,
    SharedThreadInvitationDecision, WorkspaceDrainNoticeCheck, WorkspaceDrainNoticeDecision,
    WorkspaceDrainNoticeSkip, WorkspaceResourceVisibility, admit_direct_send_enqueue,
    admit_mail_delivery, admit_shared_thread_invitation, admit_workspace_drain_notice,
};
use hegel::generators as gs;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use workspace_model::workspace_collaboration_wire::{
    CollaborationCaller, SessionRef, WorkspaceCollaborationRefusal, WorkspaceCollaborationState,
};
use workspace_model::{PersonId, ThreadId, WorkspaceId};

const CAMPAIGN_CASES: u64 = 320;
const WORKSPACES: usize = 4;

fn ws(index: usize) -> WorkspaceId {
    id(u32::try_from(index + 1).unwrap())
}

fn thread_id(index: usize) -> ThreadId {
    id(u32::try_from(100 + index).unwrap())
}

fn person_id(index: usize) -> PersonId {
    id(u32::try_from(200 + index).unwrap())
}

fn make_caller(is_person: bool, person_idx: usize) -> CollaborationCaller {
    if is_person {
        CollaborationCaller::Person {
            person_id: person_id(person_idx),
        }
    } else {
        CollaborationCaller::Session {
            session: SessionRef {
                machine_id: id(900),
                session_id: "codex/session-pbt".parse().unwrap(),
            },
        }
    }
}

fn ordered_pair(a: usize, b: usize) -> (usize, usize) {
    if a < b { (a, b) } else { (b, a) }
}

fn draw_index(tc: &hegel::TestCase, len: usize) -> usize {
    let max = u8::try_from(len.min(255) - 1).unwrap();
    usize::from(tc.draw(gs::integers::<u8>().max_value(max)))
}

fn draw_ws(tc: &hegel::TestCase) -> usize {
    draw_index(tc, WORKSPACES)
}

fn bump(counter: &AtomicUsize) {
    counter.fetch_add(1, Ordering::Relaxed);
}

struct CheckpointWorld {
    allowances: [bool; WORKSPACES],
    bilaterals: BTreeMap<(usize, usize), OracleBilateral>,
    invitations: BTreeSet<(usize, usize)>,
    /// `(thread_idx, invited_ws_idx)` pairs that were previously invited and later revoked.
    revoked_invitations: BTreeSet<(usize, usize)>,
    in_flight: Vec<InFlightMail>,
}

impl CheckpointWorld {
    fn new() -> Self {
        Self {
            allowances: [true; WORKSPACES],
            bilaterals: BTreeMap::new(),
            invitations: BTreeSet::new(),
            revoked_invitations: BTreeSet::new(),
            in_flight: Vec::new(),
        }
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

    /// Independent oracle projection into optional wire state (never calls production helpers).
    const fn expected_wire_state(self) -> Option<WorkspaceCollaborationState> {
        match self {
            Self::Absent => None,
            Self::Proposed => Some(WorkspaceCollaborationState::Proposed),
            Self::Active => Some(WorkspaceCollaborationState::Active),
            Self::Revoked => Some(WorkspaceCollaborationState::Revoked),
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct InFlightMail {
    origin: usize,
    recipient: usize,
    thread_idx: Option<usize>,
}

#[derive(Default)]
struct CheckpointReach {
    cp1_same_ws_admitted: AtomicUsize,
    cp1_cross_ws_admitted: AtomicUsize,
    cp1_sender_allowance_refused_with_active_collab: AtomicUsize,
    cp1_recipient_allowance_refused_with_active_collab: AtomicUsize,
    cp1_bilateral_absent_refused_with_active_allowances: AtomicUsize,
    cp1_bilateral_proposed_refused_with_active_allowances: AtomicUsize,
    cp1_bilateral_revoked_refused_with_active_allowances: AtomicUsize,
    cp2_same_ws_internal_admitted: AtomicUsize,
    cp2_cross_ws_invited_thread_admitted: AtomicUsize,
    cp2_cross_ws_internal_project_refused_while_active: AtomicUsize,
    cp2_cross_ws_internal_worklog_refused_while_active: AtomicUsize,
    cp2_cross_ws_uninvited_thread_refused_while_active: AtomicUsize,
    cp2_cross_ws_allowance_refused_with_active_collab_and_invite: AtomicUsize,
    cp2_defensive_stale_invite_bilateral_absent_refused_with_active_allowance: AtomicUsize,
    cp2_defensive_stale_invite_bilateral_proposed_refused_with_active_allowance: AtomicUsize,
    cp2_cross_ws_bilateral_revoked_refused_with_active_allowance: AtomicUsize,
    cp3_same_ws_delivered: AtomicUsize,
    cp3_cross_ws_dm_delivered: AtomicUsize,
    cp3_inflight_shared_thread_delivered: AtomicUsize,
    cp3_cross_ws_allowance_blocked_with_active_collab: AtomicUsize,
    cp3_cross_ws_bilateral_absent_blocked_with_active_allowance: AtomicUsize,
    cp3_cross_ws_bilateral_proposed_blocked_with_active_allowance: AtomicUsize,
    cp3_cross_ws_bilateral_revoked_blocked_with_active_allowance: AtomicUsize,
    cp3_inflight_invitation_revoked_blocked_with_active_collab_and_allowance: AtomicUsize,
    cp3_inflight_blocked_by_allowance_only: AtomicUsize,
    cp3_inflight_blocked_by_bilateral_only: AtomicUsize,
    invite_ok: AtomicUsize,
    invite_refused_non_person: AtomicUsize,
    invite_refused_same_ws: AtomicUsize,
    invite_refused_wrong_host: AtomicUsize,
    invite_refused_inactive_collab: AtomicUsize,
    invite_refused_duplicate: AtomicUsize,
}

fn allowance_of(active: bool) -> MachineWorkspaceAllowance {
    if active {
        MachineWorkspaceAllowance::Active
    } else {
        MachineWorkspaceAllowance::Withdrawn
    }
}

fn check_cp1(reach: &CheckpointReach, world: &mut CheckpointWorld, a: usize, b: usize) {
    let bilat = world.bilateral(a, b);
    let actual = admit_direct_send_enqueue(&DirectSendEnqueueCheck {
        sender_workspace_id: ws(a),
        sender_allowance: allowance_of(world.allowances[a]),
        recipient_workspace_id: ws(b),
        recipient_allowance: allowance_of(world.allowances[b]),
        bilateral_state: bilat.to_prod(),
    });
    if !world.allowances[a] {
        assert_eq!(
            actual,
            DirectSendEnqueueDecision::Refused(
                DirectSendEnqueueRefusal::SenderWorkspaceAllowanceWithdrawn
            )
        );
        if a != b && bilat == OracleBilateral::Active {
            bump(&reach.cp1_sender_allowance_refused_with_active_collab);
        }
    } else if !world.allowances[b] {
        assert_eq!(
            actual,
            DirectSendEnqueueDecision::Refused(
                DirectSendEnqueueRefusal::RecipientWorkspaceAllowanceWithdrawn
            )
        );
        if a != b && bilat == OracleBilateral::Active {
            bump(&reach.cp1_recipient_allowance_refused_with_active_collab);
        }
    } else if a == b {
        assert_eq!(actual, DirectSendEnqueueDecision::Admitted);
        bump(&reach.cp1_same_ws_admitted);
    } else {
        match bilat {
            OracleBilateral::Active => {
                assert_eq!(actual, DirectSendEnqueueDecision::Admitted);
                bump(&reach.cp1_cross_ws_admitted);
                world.in_flight.push(InFlightMail {
                    origin: a,
                    recipient: b,
                    thread_idx: None,
                });
            }
            OracleBilateral::Absent => {
                assert_eq!(
                    actual,
                    DirectSendEnqueueDecision::Refused(
                        DirectSendEnqueueRefusal::BilateralCollaborationInactive {
                            state: bilat.to_prod(),
                        }
                    )
                );
                bump(&reach.cp1_bilateral_absent_refused_with_active_allowances);
            }
            OracleBilateral::Proposed => {
                assert_eq!(
                    actual,
                    DirectSendEnqueueDecision::Refused(
                        DirectSendEnqueueRefusal::BilateralCollaborationInactive {
                            state: bilat.to_prod(),
                        }
                    )
                );
                bump(&reach.cp1_bilateral_proposed_refused_with_active_allowances);
            }
            OracleBilateral::Revoked => {
                assert_eq!(
                    actual,
                    DirectSendEnqueueDecision::Refused(
                        DirectSendEnqueueRefusal::BilateralCollaborationInactive {
                            state: bilat.to_prod(),
                        }
                    )
                );
                bump(&reach.cp1_bilateral_revoked_refused_with_active_allowances);
            }
        }
    }
}

fn check_cp2(
    tc: &hegel::TestCase,
    reach: &CheckpointReach,
    world: &mut CheckpointWorld,
    a: usize,
    b: usize,
) {
    let recipient_allowed = world.allowances[b];
    let bilat = world.bilateral(a, b);
    // Strictly reflect real world invitation history; never synthesize `invited = true` here.
    let invited = world.invitations.contains(&(a, b));
    let (resource, is_invited_thread) = match tc.draw(gs::integers::<u8>().max_value(4)) {
        0 => (WorkspaceResourceVisibility::InternalProject, false),
        1 => (WorkspaceResourceVisibility::InternalWorkLog, false),
        _ => (
            WorkspaceResourceVisibility::Thread {
                thread_id: thread_id(a),
                invited_to_recipient_workspace: invited,
            },
            invited,
        ),
    };
    let actual = admit_workspace_drain_notice(&WorkspaceDrainNoticeCheck {
        source_workspace_id: ws(a),
        recipient_workspace_id: ws(b),
        recipient_allowance: allowance_of(recipient_allowed),
        bilateral_state: bilat.to_prod(),
        resource: resource.clone(),
    });
    if !recipient_allowed {
        assert_eq!(
            actual,
            WorkspaceDrainNoticeDecision::Skip(
                WorkspaceDrainNoticeSkip::RecipientWorkspaceAllowanceWithdrawn
            )
        );
        if a != b && bilat == OracleBilateral::Active && is_invited_thread {
            bump(&reach.cp2_cross_ws_allowance_refused_with_active_collab_and_invite);
        }
    } else if a == b {
        assert_eq!(actual, WorkspaceDrainNoticeDecision::Fanout);
        if matches!(
            resource,
            WorkspaceResourceVisibility::InternalProject
                | WorkspaceResourceVisibility::InternalWorkLog
        ) {
            bump(&reach.cp2_same_ws_internal_admitted);
        }
    } else {
        match resource {
            WorkspaceResourceVisibility::InternalProject => {
                assert_eq!(
                    actual,
                    WorkspaceDrainNoticeDecision::Skip(
                        WorkspaceDrainNoticeSkip::InternalProjectPrivate
                    )
                );
                if bilat == OracleBilateral::Active {
                    bump(&reach.cp2_cross_ws_internal_project_refused_while_active);
                }
            }
            WorkspaceResourceVisibility::InternalWorkLog => {
                assert_eq!(
                    actual,
                    WorkspaceDrainNoticeDecision::Skip(
                        WorkspaceDrainNoticeSkip::InternalWorkLogPrivate
                    )
                );
                if bilat == OracleBilateral::Active {
                    bump(&reach.cp2_cross_ws_internal_worklog_refused_while_active);
                }
            }
            WorkspaceResourceVisibility::Thread {
                thread_id: tid,
                invited_to_recipient_workspace: false,
            } => {
                assert_eq!(
                    actual,
                    WorkspaceDrainNoticeDecision::Skip(
                        WorkspaceDrainNoticeSkip::ThreadNotInvitedToWorkspace { thread_id: tid }
                    )
                );
                if bilat == OracleBilateral::Active {
                    bump(&reach.cp2_cross_ws_uninvited_thread_refused_while_active);
                }
            }
            WorkspaceResourceVisibility::Thread {
                invited_to_recipient_workspace: true,
                ..
            } => match bilat {
                OracleBilateral::Active => {
                    assert_eq!(actual, WorkspaceDrainNoticeDecision::Fanout);
                    bump(&reach.cp2_cross_ws_invited_thread_admitted);
                    world.in_flight.push(InFlightMail {
                        origin: a,
                        recipient: b,
                        thread_idx: Some(a),
                    });
                }
                OracleBilateral::Revoked => {
                    assert_eq!(
                        actual,
                        WorkspaceDrainNoticeDecision::Skip(
                            WorkspaceDrainNoticeSkip::BilateralCollaborationInactive {
                                state: bilat.to_prod(),
                            }
                        )
                    );
                    bump(&reach.cp2_cross_ws_bilateral_revoked_refused_with_active_allowance);
                }
                OracleBilateral::Absent | OracleBilateral::Proposed => {
                    assert_eq!(
                        actual,
                        WorkspaceDrainNoticeDecision::Skip(
                            WorkspaceDrainNoticeSkip::BilateralCollaborationInactive {
                                state: bilat.to_prod(),
                            }
                        )
                    );
                }
            },
        }
    }
}

/// Defensive stateless-snapshot probe for `Absent`/`Proposed` pairs: monotone `Active`-gated
/// invitation history can never hold a real invitation in `Absent` or `Proposed`, so this probe
/// isolates the pure CP2 guard against a stale `invited_to_recipient_workspace: true` input without
/// crediting any lifecycle-history floor or mutating `world.in_flight`.
fn check_cp2_defensive_stale_invite_probe(
    reach: &CheckpointReach,
    world: &CheckpointWorld,
    a: usize,
    b: usize,
) {
    if a == b || !world.allowances[b] {
        return;
    }
    let bilat = world.bilateral(a, b);
    if !matches!(bilat, OracleBilateral::Absent | OracleBilateral::Proposed) {
        return;
    }
    let actual = admit_workspace_drain_notice(&WorkspaceDrainNoticeCheck {
        source_workspace_id: ws(a),
        recipient_workspace_id: ws(b),
        recipient_allowance: MachineWorkspaceAllowance::Active,
        bilateral_state: bilat.to_prod(),
        resource: WorkspaceResourceVisibility::Thread {
            thread_id: thread_id(a),
            invited_to_recipient_workspace: true,
        },
    });
    assert_eq!(
        actual,
        WorkspaceDrainNoticeDecision::Skip(
            WorkspaceDrainNoticeSkip::BilateralCollaborationInactive {
                state: bilat.to_prod(),
            }
        )
    );
    match bilat {
        OracleBilateral::Absent => {
            bump(&reach.cp2_defensive_stale_invite_bilateral_absent_refused_with_active_allowance);
        }
        OracleBilateral::Proposed => {
            bump(
                &reach.cp2_defensive_stale_invite_bilateral_proposed_refused_with_active_allowance,
            );
        }
        OracleBilateral::Active | OracleBilateral::Revoked => {}
    }
}

fn check_cp3(
    reach: &CheckpointReach,
    world: &CheckpointWorld,
    item: InFlightMail,
    from_inflight: bool,
) {
    let recipient_allowed = world.allowances[item.recipient];
    let bilat = world.bilateral(item.origin, item.recipient);
    let invited = item
        .thread_idx
        .is_some_and(|t| world.invitations.contains(&(t, item.recipient)));
    // For DMs no invitation is required; for shared-thread notices the invitation must still be active.
    let invitation_valid = item.thread_idx.is_none() || invited;
    let scope = match item.thread_idx {
        None => MailDeliveryScope::DirectMessage,
        Some(t) => MailDeliveryScope::SharedThreadNotice {
            thread_id: thread_id(t),
            invitation_still_active: invited,
        },
    };
    let actual = admit_mail_delivery(&MailDeliveryCheck {
        origin_workspace_id: ws(item.origin),
        recipient_workspace_id: ws(item.recipient),
        recipient_allowance: allowance_of(recipient_allowed),
        bilateral_state: bilat.to_prod(),
        scope,
    });
    if !recipient_allowed {
        assert_eq!(
            actual,
            MailDeliveryDecision::Block(MailDeliveryBlock::RecipientWorkspaceAllowanceWithdrawn)
        );
        if item.origin != item.recipient && bilat == OracleBilateral::Active {
            bump(&reach.cp3_cross_ws_allowance_blocked_with_active_collab);
            // Single-cause isolation: bilateral is Active and (for notices) invitation is still active.
            if from_inflight && invitation_valid {
                bump(&reach.cp3_inflight_blocked_by_allowance_only);
            }
        }
    } else if item.origin == item.recipient {
        assert_eq!(actual, MailDeliveryDecision::Deliver);
        bump(&reach.cp3_same_ws_delivered);
    } else {
        match bilat {
            OracleBilateral::Absent => {
                assert_eq!(
                    actual,
                    MailDeliveryDecision::Block(
                        MailDeliveryBlock::BilateralCollaborationInactive {
                            state: bilat.to_prod(),
                        }
                    )
                );
                bump(&reach.cp3_cross_ws_bilateral_absent_blocked_with_active_allowance);
            }
            OracleBilateral::Proposed => {
                assert_eq!(
                    actual,
                    MailDeliveryDecision::Block(
                        MailDeliveryBlock::BilateralCollaborationInactive {
                            state: bilat.to_prod(),
                        }
                    )
                );
                bump(&reach.cp3_cross_ws_bilateral_proposed_blocked_with_active_allowance);
            }
            OracleBilateral::Revoked => {
                assert_eq!(
                    actual,
                    MailDeliveryDecision::Block(
                        MailDeliveryBlock::BilateralCollaborationInactive {
                            state: bilat.to_prod(),
                        }
                    )
                );
                bump(&reach.cp3_cross_ws_bilateral_revoked_blocked_with_active_allowance);
                // Single-cause isolation: recipient allowance is Active and (for notices) invitation is still active.
                if from_inflight && invitation_valid {
                    bump(&reach.cp3_inflight_blocked_by_bilateral_only);
                }
            }
            OracleBilateral::Active => match item.thread_idx {
                None => {
                    assert_eq!(actual, MailDeliveryDecision::Deliver);
                    bump(&reach.cp3_cross_ws_dm_delivered);
                }
                Some(t) if !invited => {
                    assert_eq!(
                        actual,
                        MailDeliveryDecision::Block(
                            MailDeliveryBlock::SharedThreadInvitationRevoked {
                                thread_id: thread_id(t),
                            }
                        )
                    );
                    // Require full end-to-end history: the notice was admitted into `in_flight`
                    // via CP2 while invited, and the invitation was subsequently revoked.
                    if from_inflight && world.revoked_invitations.contains(&(t, item.recipient)) {
                        bump(
                            &reach.cp3_inflight_invitation_revoked_blocked_with_active_collab_and_allowance,
                        );
                    }
                }
                Some(_) => {
                    assert_eq!(actual, MailDeliveryDecision::Deliver);
                    // Require genuine CP2 admission into `in_flight` before CP3 delivery.
                    if from_inflight {
                        bump(&reach.cp3_inflight_shared_thread_delivered);
                    }
                }
            },
        }
    }
}

fn check_invite(
    tc: &hegel::TestCase,
    reach: &CheckpointReach,
    world: &mut CheckpointWorld,
    a: usize,
    b: usize,
) {
    let bilat = world.bilateral(a, b);
    let is_person = tc.draw(gs::integers::<u8>().max_value(4)) != 0;
    let person_idx = usize::from(tc.draw(gs::integers::<u8>().max_value(3)));
    let t = if tc.draw(gs::integers::<u8>().max_value(3)) == 0 {
        draw_ws(tc)
    } else {
        a
    };
    let already = world.invitations.contains(&(t, b));
    let actual = admit_shared_thread_invitation(&SharedThreadInvitationCheck {
        caller: make_caller(is_person, person_idx),
        host_workspace_id: ws(a),
        thread_workspace_id: ws(t),
        thread_id: thread_id(t),
        invited_workspace_id: ws(b),
        bilateral_state: bilat.to_prod(),
        already_invited: already,
    });
    if !is_person {
        assert_eq!(
            actual,
            SharedThreadInvitationDecision::Refused(
                WorkspaceCollaborationRefusal::PersonCallerRequired {}
            )
        );
        bump(&reach.invite_refused_non_person);
    } else if a == b {
        assert_eq!(
            actual,
            SharedThreadInvitationDecision::Refused(
                WorkspaceCollaborationRefusal::SameWorkspaceNotAllowed {
                    workspace_id: ws(a),
                }
            )
        );
        bump(&reach.invite_refused_same_ws);
    } else if t != a {
        assert_eq!(
            actual,
            SharedThreadInvitationDecision::Refused(
                WorkspaceCollaborationRefusal::ThreadNotInHostWorkspace {
                    host_workspace_id: ws(a),
                    thread_id: thread_id(t),
                }
            )
        );
        bump(&reach.invite_refused_wrong_host);
    } else if bilat != OracleBilateral::Active {
        let (lo, hi) = ordered_pair(a, b);
        assert_eq!(
            actual,
            SharedThreadInvitationDecision::Refused(
                WorkspaceCollaborationRefusal::CollaborationNotActive {
                    workspace_a_id: ws(lo),
                    workspace_b_id: ws(hi),
                    state: bilat.expected_wire_state(),
                }
            )
        );
        bump(&reach.invite_refused_inactive_collab);
    } else if already {
        assert_eq!(
            actual,
            SharedThreadInvitationDecision::Refused(
                WorkspaceCollaborationRefusal::SharedThreadAlreadyInvited {
                    thread_id: thread_id(t),
                    invited_workspace_id: ws(b),
                }
            )
        );
        bump(&reach.invite_refused_duplicate);
    } else {
        assert_eq!(
            actual,
            SharedThreadInvitationDecision::Admitted {
                invited_by_person_id: person_id(person_idx),
            }
        );
        world.invitations.insert((t, b));
        world.revoked_invitations.remove(&(t, b));
        bump(&reach.invite_ok);
    }
}

fn pick_pair_maybe_known(
    tc: &hegel::TestCase,
    bilaterals: &BTreeMap<(usize, usize), OracleBilateral>,
    fallback: (usize, usize),
) -> (usize, usize) {
    let pairs: Vec<(usize, usize)> = bilaterals.keys().copied().collect();
    if !pairs.is_empty() && tc.draw(gs::booleans()) {
        let (lo, hi) = pairs[draw_index(tc, pairs.len())];
        if tc.draw(gs::booleans()) {
            (lo, hi)
        } else {
            (hi, lo)
        }
    } else {
        fallback
    }
}

fn step_inflight_shared_thread_revocation(
    tc: &hegel::TestCase,
    reach: &CheckpointReach,
    world: &mut CheckpointWorld,
    fallback: (usize, usize),
) {
    let ready_revoked: Vec<InFlightMail> = world
        .in_flight
        .iter()
        .copied()
        .filter(|m| {
            world.allowances[m.recipient]
                && world.bilateral(m.origin, m.recipient) == OracleBilateral::Active
                && m.thread_idx
                    .is_some_and(|t| world.revoked_invitations.contains(&(t, m.recipient)))
        })
        .collect();
    if !ready_revoked.is_empty() {
        let item = ready_revoked[draw_index(tc, ready_revoked.len())];
        check_cp3(reach, world, item, true);
        return;
    }
    let queued_active: Vec<InFlightMail> = world
        .in_flight
        .iter()
        .copied()
        .filter(|m| {
            m.thread_idx
                .is_some_and(|t| world.invitations.contains(&(t, m.recipient)))
                && world.bilateral(m.origin, m.recipient) == OracleBilateral::Active
        })
        .collect();
    if !queued_active.is_empty() {
        let item = queued_active[draw_index(tc, queued_active.len())];
        if tc.draw(gs::booleans()) {
            check_cp3(reach, world, item, true);
        } else if let Some(t) = item.thread_idx
            && world.invitations.remove(&(t, item.recipient))
        {
            world.revoked_invitations.insert((t, item.recipient));
        }
        return;
    }
    let active_invites: Vec<(usize, usize)> = world
        .invitations
        .iter()
        .copied()
        .filter(|&(src, dst)| {
            world.allowances[dst] && world.bilateral(src, dst) == OracleBilateral::Active
        })
        .collect();
    if !active_invites.is_empty() {
        let (src, dst) = active_invites[draw_index(tc, active_invites.len())];
        check_cp2(tc, reach, world, src, dst);
        return;
    }
    check_cp1(reach, world, fallback.0, fallback.1);
}

#[test]
fn hegel_campaign_2_three_checkpoints_and_shared_thread_isolation() {
    let reach = CheckpointReach::default();

    hegel::Hegel::new(|tc: hegel::TestCase| {
        let mut world = CheckpointWorld::new();

        let steps = tc.draw(gs::integers::<u8>().min_value(30).max_value(60));
        for _ in 0..steps {
            let op = tc.draw(gs::integers::<u8>().max_value(8));
            let a = draw_ws(&tc);
            let b = draw_ws(&tc);
            match op {
                0 => {
                    let non_terminal: Vec<(usize, usize)> = world
                        .bilaterals
                        .iter()
                        .filter_map(|(&k, &v)| {
                            matches!(v, OracleBilateral::Proposed | OracleBilateral::Active)
                                .then_some(k)
                        })
                        .collect();
                    let key = if !non_terminal.is_empty()
                        && tc.draw(gs::integers::<u8>().max_value(2)) != 0
                    {
                        non_terminal[draw_index(&tc, non_terminal.len())]
                    } else {
                        let peer =
                            (a + 1 + usize::from(tc.draw(gs::integers::<u8>().max_value(2))))
                                % WORKSPACES;
                        ordered_pair(a, peer)
                    };
                    let cur = world
                        .bilaterals
                        .get(&key)
                        .copied()
                        .unwrap_or(OracleBilateral::Absent);
                    let next = match cur {
                        OracleBilateral::Absent => OracleBilateral::Proposed,
                        OracleBilateral::Proposed => {
                            if tc.draw(gs::integers::<u8>().max_value(4)) == 0 {
                                OracleBilateral::Revoked
                            } else {
                                OracleBilateral::Active
                            }
                        }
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
                1 => world.allowances[a] = !world.allowances[a],
                2 => {
                    let active_pairs: Vec<(usize, usize)> = world
                        .bilaterals
                        .iter()
                        .filter_map(|(&k, &v)| (v == OracleBilateral::Active).then_some(k))
                        .collect();
                    let (host, invited_ws) = match tc.draw(gs::integers::<u8>().max_value(3)) {
                        0 if !world.invitations.is_empty() => {
                            let items: Vec<(usize, usize)> =
                                world.invitations.iter().copied().collect();
                            items[draw_index(&tc, items.len())]
                        }
                        1 | 2 if !active_pairs.is_empty() => {
                            let (lo, hi) = active_pairs[draw_index(&tc, active_pairs.len())];
                            if tc.draw(gs::booleans()) {
                                (lo, hi)
                            } else {
                                (hi, lo)
                            }
                        }
                        _ => (a, b),
                    };
                    check_invite(&tc, &reach, &mut world, host, invited_ws);
                }
                3 => {
                    let active_invites: Vec<(usize, usize)> = world
                        .invitations
                        .iter()
                        .copied()
                        .filter(|&(t, r)| world.bilateral(t, r) == OracleBilateral::Active)
                        .collect();
                    if !active_invites.is_empty() {
                        let queued_invites: Vec<(usize, usize)> = active_invites
                            .iter()
                            .copied()
                            .filter(|&(t, r)| {
                                world
                                    .in_flight
                                    .iter()
                                    .any(|m| m.thread_idx == Some(t) && m.recipient == r)
                            })
                            .collect();
                        let victim = if !queued_invites.is_empty() {
                            Some(queued_invites[draw_index(&tc, queued_invites.len())])
                        } else if tc.draw(gs::integers::<u8>().max_value(3)) == 0 {
                            Some(active_invites[draw_index(&tc, active_invites.len())])
                        } else {
                            None
                        };
                        if let Some(victim) = victim
                            && world.invitations.remove(&victim)
                        {
                            world.revoked_invitations.insert(victim);
                        }
                    }
                }
                4 => {
                    let (src, dst) = pick_pair_maybe_known(&tc, &world.bilaterals, (a, b));
                    check_cp1(&reach, &mut world, src, dst);
                }
                5 => {
                    let revoked_invites: Vec<(usize, usize)> = world
                        .invitations
                        .iter()
                        .copied()
                        .filter(|&(s, d)| world.bilateral(s, d) == OracleBilateral::Revoked)
                        .collect();
                    let (src, dst) = if !revoked_invites.is_empty() && tc.draw(gs::booleans()) {
                        revoked_invites[draw_index(&tc, revoked_invites.len())]
                    } else if !world.invitations.is_empty()
                        && tc.draw(gs::integers::<u8>().max_value(2)) != 0
                    {
                        let items: Vec<(usize, usize)> =
                            world.invitations.iter().copied().collect();
                        items[draw_index(&tc, items.len())]
                    } else {
                        pick_pair_maybe_known(&tc, &world.bilaterals, (a, b))
                    };
                    check_cp2(&tc, &reach, &mut world, src, dst);
                    check_cp2_defensive_stale_invite_probe(&reach, &world, src, dst);
                }
                6 => {
                    let item = if !world.revoked_invitations.is_empty()
                        && tc.draw(gs::integers::<u8>().max_value(2)) != 0
                    {
                        let items: Vec<(usize, usize)> =
                            world.revoked_invitations.iter().copied().collect();
                        let (host, invited_ws) = items[draw_index(&tc, items.len())];
                        InFlightMail {
                            origin: host,
                            recipient: invited_ws,
                            thread_idx: Some(host),
                        }
                    } else if !world.invitations.is_empty() && tc.draw(gs::booleans()) {
                        let items: Vec<(usize, usize)> =
                            world.invitations.iter().copied().collect();
                        let (host, invited_ws) = items[draw_index(&tc, items.len())];
                        InFlightMail {
                            origin: host,
                            recipient: invited_ws,
                            thread_idx: Some(host),
                        }
                    } else {
                        let (src, dst) = pick_pair_maybe_known(&tc, &world.bilaterals, (a, b));
                        InFlightMail {
                            origin: src,
                            recipient: dst,
                            thread_idx: tc.draw(gs::booleans()).then_some(src),
                        }
                    };
                    check_cp3(&reach, &world, item, false);
                }
                7 => {
                    if !world.in_flight.is_empty() {
                        let single_cause_blocked: Vec<InFlightMail> = world
                            .in_flight
                            .iter()
                            .copied()
                            .filter(|m| {
                                let inv_ok = m
                                    .thread_idx
                                    .is_none_or(|t| world.invitations.contains(&(t, m.recipient)));
                                let bilat = world.bilateral(m.origin, m.recipient);
                                inv_ok
                                    && ((!world.allowances[m.recipient]
                                        && bilat == OracleBilateral::Active)
                                        || (world.allowances[m.recipient]
                                            && bilat == OracleBilateral::Revoked))
                            })
                            .collect();
                        let deliverable_notices: Vec<InFlightMail> = world
                            .in_flight
                            .iter()
                            .copied()
                            .filter(|m| {
                                world.allowances[m.recipient]
                                    && world.bilateral(m.origin, m.recipient)
                                        == OracleBilateral::Active
                                    && m.thread_idx.is_some_and(|t| {
                                        world.invitations.contains(&(t, m.recipient))
                                    })
                            })
                            .collect();
                        let item = match tc.draw(gs::integers::<u8>().max_value(2)) {
                            0 if !single_cause_blocked.is_empty() => {
                                single_cause_blocked[draw_index(&tc, single_cause_blocked.len())]
                            }
                            1 if !deliverable_notices.is_empty() => {
                                deliverable_notices[draw_index(&tc, deliverable_notices.len())]
                            }
                            _ => world.in_flight[draw_index(&tc, world.in_flight.len())],
                        };
                        check_cp3(&reach, &world, item, true);
                    } else {
                        let (src, dst) = pick_pair_maybe_known(&tc, &world.bilaterals, (a, b));
                        check_cp1(&reach, &mut world, src, dst);
                    }
                }
                _ => step_inflight_shared_thread_revocation(&tc, &reach, &mut world, (a, b)),
            }
        }
    })
    .settings(hegel::Settings::new().test_cases(CAMPAIGN_CASES))
    .run();

    macro_rules! check_floor {
        ($field:ident) => {
            assert!(
                reach.$field.load(Ordering::Relaxed) > 0,
                "campaign 2 branch `{}` was never reached across {CAMPAIGN_CASES} sequences",
                stringify!($field)
            );
        };
    }
    check_floor!(cp1_same_ws_admitted);
    check_floor!(cp1_cross_ws_admitted);
    check_floor!(cp1_sender_allowance_refused_with_active_collab);
    check_floor!(cp1_recipient_allowance_refused_with_active_collab);
    check_floor!(cp1_bilateral_absent_refused_with_active_allowances);
    check_floor!(cp1_bilateral_proposed_refused_with_active_allowances);
    check_floor!(cp1_bilateral_revoked_refused_with_active_allowances);
    check_floor!(cp2_same_ws_internal_admitted);
    check_floor!(cp2_cross_ws_invited_thread_admitted);
    check_floor!(cp2_cross_ws_internal_project_refused_while_active);
    check_floor!(cp2_cross_ws_internal_worklog_refused_while_active);
    check_floor!(cp2_cross_ws_uninvited_thread_refused_while_active);
    check_floor!(cp2_cross_ws_allowance_refused_with_active_collab_and_invite);
    check_floor!(cp2_defensive_stale_invite_bilateral_absent_refused_with_active_allowance);
    check_floor!(cp2_defensive_stale_invite_bilateral_proposed_refused_with_active_allowance);
    check_floor!(cp2_cross_ws_bilateral_revoked_refused_with_active_allowance);
    check_floor!(cp3_same_ws_delivered);
    check_floor!(cp3_cross_ws_dm_delivered);
    check_floor!(cp3_inflight_shared_thread_delivered);
    check_floor!(cp3_cross_ws_allowance_blocked_with_active_collab);
    check_floor!(cp3_cross_ws_bilateral_absent_blocked_with_active_allowance);
    check_floor!(cp3_cross_ws_bilateral_proposed_blocked_with_active_allowance);
    check_floor!(cp3_cross_ws_bilateral_revoked_blocked_with_active_allowance);
    check_floor!(cp3_inflight_invitation_revoked_blocked_with_active_collab_and_allowance);
    check_floor!(cp3_inflight_blocked_by_allowance_only);
    check_floor!(cp3_inflight_blocked_by_bilateral_only);
    check_floor!(invite_ok);
    check_floor!(invite_refused_non_person);
    check_floor!(invite_refused_same_ws);
    check_floor!(invite_refused_wrong_host);
    check_floor!(invite_refused_inactive_collab);
    check_floor!(invite_refused_duplicate);
}
