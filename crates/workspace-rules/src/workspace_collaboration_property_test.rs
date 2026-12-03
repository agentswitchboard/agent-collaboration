//! Tier 2 Hegel property campaign 1 (`hegeltest = "=0.52.6"`): bilateral workspace collaboration
//! governance (`Proposed -> Active -> Revoked`, pair uniqueness in either direction, dual-workspace
//! approval, terminal revocation, JSON view round-trip).
//!
//! Expected outcomes are computed by an independent pure spec oracle inside this module without
//! calling any production decision helper; every branch counter is asserted `> 0` across 320 sequences.
use crate::fixtures::id;
use crate::workspace_collaboration_machine::{
    BilateralProposalInput, WorkspaceCollaborationEffect, WorkspaceCollaborationEvent,
    WorkspaceCollaborationMachine, WorkspaceCollaborationRecord,
    WorkspaceCollaborationTransitionRefusal, propose_bilateral_collaboration,
};
use hegel::generators as gs;
use state_machine_core::{StateMachine, StateTag, TransitionError};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use workspace_model::workspace_collaboration_wire::{
    CollaborationCaller, SessionRef, WorkspaceCollaborationRefusal, WorkspaceCollaborationView,
};
use workspace_model::{
    PersonId, Timestamp, WorkspaceCollaborationId, WorkspaceId, decode_json, encode_json,
};

const CAMPAIGN_CASES: u64 = 320;
const WORKSPACES: usize = 4;

fn ws(index: usize) -> WorkspaceId {
    id(u32::try_from(index + 1).unwrap())
}

fn person_id(index: usize) -> PersonId {
    id(u32::try_from(200 + index).unwrap())
}

fn collab_id(seq: u32) -> WorkspaceCollaborationId {
    id(1_000 + seq)
}

fn tick(step: u32) -> Timestamp {
    format!("2026-12-03T10:{:02}:{:02}Z", step / 60, step % 60)
        .parse()
        .unwrap()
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

#[derive(Default)]
struct GovernanceState {
    prod: BTreeMap<(usize, usize), WorkspaceCollaborationRecord>,
    oracle: BTreeMap<(usize, usize), OracleCollab>,
    next_seq: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum OraclePhase {
    Proposed,
    Active,
    Revoked,
}

#[derive(Clone, Debug)]
struct OracleCollab {
    collab_seq: u32,
    low: usize,
    high: usize,
    proposer: usize,
    phase: OraclePhase,
}

#[derive(Default)]
struct GovernanceReach {
    propose_ok_ordered: AtomicUsize,
    propose_ok_reversed: AtomicUsize,
    propose_refused_same_workspace: AtomicUsize,
    propose_refused_non_person: AtomicUsize,
    propose_refused_duplicate_proposed_same_dir: AtomicUsize,
    propose_refused_duplicate_proposed_reversed_dir: AtomicUsize,
    propose_refused_duplicate_active: AtomicUsize,
    propose_refused_duplicate_revoked: AtomicUsize,
    accept_ok_peer: AtomicUsize,
    accept_refused_proposer_self_approve: AtomicUsize,
    accept_refused_outsider_workspace: AtomicUsize,
    accept_refused_non_person: AtomicUsize,
    accept_refused_already_active: AtomicUsize,
    accept_refused_already_revoked: AtomicUsize,
    revoke_ok_from_proposed_by_proposer: AtomicUsize,
    revoke_ok_from_proposed_by_peer: AtomicUsize,
    revoke_ok_from_active_by_side_a: AtomicUsize,
    revoke_ok_from_active_by_side_b: AtomicUsize,
    revoke_refused_outsider_workspace: AtomicUsize,
    revoke_refused_non_person: AtomicUsize,
    revoke_refused_already_revoked: AtomicUsize,
}

fn verify_view_round_trip(record: &WorkspaceCollaborationRecord) {
    let view = record.to_view();
    let encoded = encode_json(&view).unwrap();
    let decoded: WorkspaceCollaborationView = decode_json(&encoded).unwrap();
    assert_eq!(decoded, view);
    assert_eq!(view.state(), record.state());
    assert_eq!(view.workspace_a_id(), record.pair().workspace_a_id());
    assert_eq!(view.workspace_b_id(), record.pair().workspace_b_id());
}

fn step_governance_propose(
    tc: &hegel::TestCase,
    reach: &GovernanceReach,
    state: &mut GovernanceState,
    is_person: bool,
    caller: CollaborationCaller,
    at: Timestamp,
) {
    let p = draw_ws(tc);
    let q = draw_ws(tc);
    let cid = collab_id(state.next_seq);
    let actual = propose_bilateral_collaboration(
        state.prod.values(),
        BilateralProposalInput {
            collaboration_id: cid,
            caller,
            proposing_workspace_id: ws(p),
            peer_workspace_id: ws(q),
            at,
        },
    );

    if !is_person {
        assert_eq!(
            actual,
            Err(WorkspaceCollaborationRefusal::PersonCallerRequired {})
        );
        bump(&reach.propose_refused_non_person);
        return;
    }
    if p == q {
        assert_eq!(
            actual,
            Err(WorkspaceCollaborationRefusal::SameWorkspaceNotAllowed {
                workspace_id: ws(p),
            })
        );
        bump(&reach.propose_refused_same_workspace);
        return;
    }

    let key = ordered_pair(p, q);
    if let Some(existing) = state.oracle.get(&key) {
        let existing_id = collab_id(existing.collab_seq);
        match existing.phase {
            OraclePhase::Proposed => {
                assert_eq!(
                    actual,
                    Err(
                        WorkspaceCollaborationRefusal::CollaborationAlreadyProposed {
                            collaboration_id: existing_id,
                        }
                    )
                );
                if existing.proposer == p {
                    bump(&reach.propose_refused_duplicate_proposed_same_dir);
                } else {
                    bump(&reach.propose_refused_duplicate_proposed_reversed_dir);
                }
            }
            OraclePhase::Active => {
                assert_eq!(
                    actual,
                    Err(WorkspaceCollaborationRefusal::CollaborationAlreadyActive {
                        collaboration_id: existing_id,
                    })
                );
                bump(&reach.propose_refused_duplicate_active);
            }
            OraclePhase::Revoked => {
                assert_eq!(
                    actual,
                    Err(WorkspaceCollaborationRefusal::CollaborationAlreadyRevoked {
                        collaboration_id: existing_id,
                    })
                );
                bump(&reach.propose_refused_duplicate_revoked);
            }
        }
        return;
    }

    let (record, effect) = actual.expect("oracle expects propose ok");
    assert_eq!(effect, WorkspaceCollaborationEffect::RecordProposed);
    assert_eq!(record.state_tag(), "proposed");
    assert!(!record.is_terminal());
    assert_eq!(record.pair().workspace_a_id(), &ws(key.0));
    assert_eq!(record.pair().workspace_b_id(), &ws(key.1));
    verify_view_round_trip(&record);
    bump(if p < q {
        &reach.propose_ok_ordered
    } else {
        &reach.propose_ok_reversed
    });
    state.oracle.insert(
        key,
        OracleCollab {
            collab_seq: state.next_seq,
            low: key.0,
            high: key.1,
            proposer: p,
            phase: OraclePhase::Proposed,
        },
    );
    state.prod.insert(key, record);
    state.next_seq += 1;
}

fn step_governance_accept(
    tc: &hegel::TestCase,
    reach: &GovernanceReach,
    state: &mut GovernanceState,
    is_person: bool,
    caller: CollaborationCaller,
    at: Timestamp,
) {
    let keys: Vec<(usize, usize)> = state.oracle.keys().copied().collect();
    let key = keys[draw_index(tc, keys.len())];
    let acting = draw_ws(tc);
    let expected = state.oracle.get(&key).unwrap().clone();
    let actual = WorkspaceCollaborationMachine::transition(
        state.prod.get(&key).unwrap(),
        WorkspaceCollaborationEvent::Accept {
            caller,
            accepting_workspace_id: ws(acting),
            at,
        },
    );

    if !is_person {
        assert_eq!(
            actual,
            Err(TransitionError::Domain(
                WorkspaceCollaborationTransitionRefusal::PersonCallerRequired
            ))
        );
        bump(&reach.accept_refused_non_person);
    } else if acting != expected.low && acting != expected.high {
        assert_eq!(
            actual,
            Err(TransitionError::Domain(
                WorkspaceCollaborationTransitionRefusal::WorkspaceNotInPair {
                    workspace_id: ws(acting),
                }
            ))
        );
        bump(&reach.accept_refused_outsider_workspace);
    } else {
        match expected.phase {
            OraclePhase::Proposed if acting == expected.proposer => {
                assert_eq!(
                    actual,
                    Err(TransitionError::Domain(
                        WorkspaceCollaborationTransitionRefusal::ProposerCannotSelfApprove {
                            proposing_workspace_id: ws(acting),
                        }
                    ))
                );
                bump(&reach.accept_refused_proposer_self_approve);
            }
            OraclePhase::Proposed => {
                let (next, effects) = actual.expect("oracle expects accept ok");
                assert_eq!(effects, vec![WorkspaceCollaborationEffect::MarkActive]);
                assert_eq!(next.state_tag(), "active");
                assert!(!next.is_terminal());
                verify_view_round_trip(&next);
                bump(&reach.accept_ok_peer);
                state.oracle.get_mut(&key).unwrap().phase = OraclePhase::Active;
                state.prod.insert(key, next);
            }
            OraclePhase::Active => {
                assert_eq!(
                    actual,
                    Err(TransitionError::Domain(
                        WorkspaceCollaborationTransitionRefusal::CollaborationAlreadyActive {
                            collaboration_id: collab_id(expected.collab_seq),
                        }
                    ))
                );
                bump(&reach.accept_refused_already_active);
            }
            OraclePhase::Revoked => {
                assert_eq!(
                    actual,
                    Err(TransitionError::Domain(
                        WorkspaceCollaborationTransitionRefusal::CollaborationAlreadyRevoked {
                            collaboration_id: collab_id(expected.collab_seq),
                        }
                    ))
                );
                bump(&reach.accept_refused_already_revoked);
            }
        }
    }
}

fn step_governance_revoke(
    tc: &hegel::TestCase,
    reach: &GovernanceReach,
    state: &mut GovernanceState,
    is_person: bool,
    caller: CollaborationCaller,
    at: Timestamp,
) {
    let keys: Vec<(usize, usize)> = state.oracle.keys().copied().collect();
    let key = keys[draw_index(tc, keys.len())];
    let acting = draw_ws(tc);
    let expected = state.oracle.get(&key).unwrap().clone();
    let actual = WorkspaceCollaborationMachine::transition(
        state.prod.get(&key).unwrap(),
        WorkspaceCollaborationEvent::Revoke {
            caller,
            revoking_workspace_id: ws(acting),
            at,
        },
    );

    if !is_person {
        assert_eq!(
            actual,
            Err(TransitionError::Domain(
                WorkspaceCollaborationTransitionRefusal::PersonCallerRequired
            ))
        );
        bump(&reach.revoke_refused_non_person);
    } else if acting != expected.low && acting != expected.high {
        assert_eq!(
            actual,
            Err(TransitionError::Domain(
                WorkspaceCollaborationTransitionRefusal::WorkspaceNotInPair {
                    workspace_id: ws(acting),
                }
            ))
        );
        bump(&reach.revoke_refused_outsider_workspace);
    } else {
        match expected.phase {
            OraclePhase::Proposed => {
                let (next, effects) = actual.expect("oracle expects revoke from proposed ok");
                assert_eq!(effects, vec![WorkspaceCollaborationEffect::MarkRevoked]);
                assert_eq!(next.state_tag(), "revoked");
                assert!(next.is_terminal());
                verify_view_round_trip(&next);
                bump(if acting == expected.proposer {
                    &reach.revoke_ok_from_proposed_by_proposer
                } else {
                    &reach.revoke_ok_from_proposed_by_peer
                });
                state.oracle.get_mut(&key).unwrap().phase = OraclePhase::Revoked;
                state.prod.insert(key, next);
            }
            OraclePhase::Active => {
                let (next, effects) = actual.expect("oracle expects revoke from active ok");
                assert_eq!(effects, vec![WorkspaceCollaborationEffect::MarkRevoked]);
                assert_eq!(next.state_tag(), "revoked");
                assert!(next.is_terminal());
                verify_view_round_trip(&next);
                bump(if acting == expected.low {
                    &reach.revoke_ok_from_active_by_side_a
                } else {
                    &reach.revoke_ok_from_active_by_side_b
                });
                state.oracle.get_mut(&key).unwrap().phase = OraclePhase::Revoked;
                state.prod.insert(key, next);
            }
            OraclePhase::Revoked => {
                assert_eq!(
                    actual,
                    Err(TransitionError::Domain(
                        WorkspaceCollaborationTransitionRefusal::CollaborationAlreadyRevoked {
                            collaboration_id: collab_id(expected.collab_seq),
                        }
                    ))
                );
                bump(&reach.revoke_refused_already_revoked);
            }
        }
    }
}

#[test]
fn hegel_campaign_1_bilateral_collaboration_governance() {
    let reach = GovernanceReach::default();

    hegel::Hegel::new(|tc: hegel::TestCase| {
        let mut state = GovernanceState {
            next_seq: 1,
            ..GovernanceState::default()
        };

        let steps = tc.draw(gs::integers::<u8>().min_value(1).max_value(45));
        for step in 0..u32::from(steps) {
            let at = tick(step);
            let is_person = tc.draw(gs::integers::<u8>().max_value(4)) != 0;
            let caller = make_caller(
                is_person,
                usize::from(tc.draw(gs::integers::<u8>().max_value(3))),
            );
            let action = if state.prod.is_empty() {
                0_u8
            } else {
                tc.draw(gs::integers::<u8>().max_value(2))
            };
            match action {
                0 => step_governance_propose(&tc, &reach, &mut state, is_person, caller, at),
                1 => step_governance_accept(&tc, &reach, &mut state, is_person, caller, at),
                _ => step_governance_revoke(&tc, &reach, &mut state, is_person, caller, at),
            }
        }
    })
    .settings(hegel::Settings::new().test_cases(CAMPAIGN_CASES))
    .run();

    for (name, counter) in [
        ("propose_ok_ordered", &reach.propose_ok_ordered),
        ("propose_ok_reversed", &reach.propose_ok_reversed),
        (
            "propose_refused_same_workspace",
            &reach.propose_refused_same_workspace,
        ),
        (
            "propose_refused_non_person",
            &reach.propose_refused_non_person,
        ),
        (
            "propose_refused_duplicate_proposed_same_dir",
            &reach.propose_refused_duplicate_proposed_same_dir,
        ),
        (
            "propose_refused_duplicate_proposed_reversed_dir",
            &reach.propose_refused_duplicate_proposed_reversed_dir,
        ),
        (
            "propose_refused_duplicate_active",
            &reach.propose_refused_duplicate_active,
        ),
        (
            "propose_refused_duplicate_revoked",
            &reach.propose_refused_duplicate_revoked,
        ),
        ("accept_ok_peer", &reach.accept_ok_peer),
        (
            "accept_refused_proposer_self_approve",
            &reach.accept_refused_proposer_self_approve,
        ),
        (
            "accept_refused_outsider_workspace",
            &reach.accept_refused_outsider_workspace,
        ),
        (
            "accept_refused_non_person",
            &reach.accept_refused_non_person,
        ),
        (
            "accept_refused_already_active",
            &reach.accept_refused_already_active,
        ),
        (
            "accept_refused_already_revoked",
            &reach.accept_refused_already_revoked,
        ),
        (
            "revoke_ok_from_proposed_by_proposer",
            &reach.revoke_ok_from_proposed_by_proposer,
        ),
        (
            "revoke_ok_from_proposed_by_peer",
            &reach.revoke_ok_from_proposed_by_peer,
        ),
        (
            "revoke_ok_from_active_by_side_a",
            &reach.revoke_ok_from_active_by_side_a,
        ),
        (
            "revoke_ok_from_active_by_side_b",
            &reach.revoke_ok_from_active_by_side_b,
        ),
        (
            "revoke_refused_outsider_workspace",
            &reach.revoke_refused_outsider_workspace,
        ),
        (
            "revoke_refused_non_person",
            &reach.revoke_refused_non_person,
        ),
        (
            "revoke_refused_already_revoked",
            &reach.revoke_refused_already_revoked,
        ),
    ] {
        assert!(
            counter.load(Ordering::Relaxed) > 0,
            "campaign 1 branch `{name}` was never reached across {CAMPAIGN_CASES} sequences"
        );
    }
}
