//! Tier 2 Hegel property campaign 1 (`hegeltest = "=0.52.6"`): bilateral workspace collaboration
//! governance (`Proposed -> Active -> Revoked`, pair uniqueness in either direction, dual-workspace
//! approval, terminal revocation, full state & metadata oracle comparison, JSON view round-trip).
//!
//! Expected outcomes and full next-state metadata are computed by an independent pure spec oracle
//! inside this module without calling any production decision helper; every branch counter is
//! asserted `> 0` across 320 sequences.
use crate::fixtures::id;
use crate::workspace_collaboration_machine::{
    BilateralProposalInput, CollaborationAcceptance, WorkspaceCollaborationEffect,
    WorkspaceCollaborationEvent, WorkspaceCollaborationMachine, WorkspaceCollaborationPhase,
    WorkspaceCollaborationRecord, WorkspaceCollaborationTransitionRefusal,
    propose_bilateral_collaboration,
};
use hegel::generators as gs;
use state_machine_core::{StateMachine, StateTag, TransitionError};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use workspace_model::workspace_collaboration_wire::{
    CollaborationCaller, CollaborationSide, SessionRef, WorkspaceCollaborationRefusal,
    WorkspaceCollaborationState, WorkspaceCollaborationView,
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

#[derive(Clone, Copy, Debug)]
struct StepCaller {
    is_person: bool,
    person_idx: usize,
}

impl StepCaller {
    fn to_wire(self) -> CollaborationCaller {
        make_caller(self.is_person, self.person_idx)
    }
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

#[derive(Clone, Debug, Eq, PartialEq)]
struct OracleCollab {
    collab_seq: u32,
    low: usize,
    high: usize,
    proposer: usize,
    proposed_by_person: usize,
    created_at: Timestamp,
    updated_at: Timestamp,
    accepted: Option<(usize, usize, Timestamp)>,
    revoked: Option<(usize, usize, Timestamp)>,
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

/// Compare every field of BOTH the returned `WorkspaceCollaborationRecord` AND the Serde JSON
/// round-tripped `WorkspaceCollaborationView` against the independent pure oracle.
fn assert_record_and_view_match_oracle(
    record: &WorkspaceCollaborationRecord,
    expected: &OracleCollab,
) {
    let expected_cid = collab_id(expected.collab_seq);
    let expected_a = ws(expected.low);
    let expected_b = ws(expected.high);
    let expected_proposer_ws = ws(expected.proposer);
    let expected_proposer_side = if expected.proposer == expected.low {
        CollaborationSide::SideA
    } else {
        CollaborationSide::SideB
    };
    let expected_proposer_person = person_id(expected.proposed_by_person);
    let (expected_state, expected_tag, expected_terminal) = match expected.phase {
        OraclePhase::Proposed => (WorkspaceCollaborationState::Proposed, "proposed", false),
        OraclePhase::Active => (WorkspaceCollaborationState::Active, "active", false),
        OraclePhase::Revoked => (WorkspaceCollaborationState::Revoked, "revoked", true),
    };
    let expected_acceptance =
        expected
            .accepted
            .map(|(acc_ws, acc_person, acc_at)| CollaborationAcceptance {
                accepted_by_workspace_id: ws(acc_ws),
                accepted_by_person_id: person_id(acc_person),
                accepted_at: acc_at,
            });
    let expected_phase = match expected.phase {
        OraclePhase::Proposed => WorkspaceCollaborationPhase::Proposed,
        OraclePhase::Active => {
            let acc = expected_acceptance
                .clone()
                .expect("oracle active requires acceptance");
            WorkspaceCollaborationPhase::Active {
                accepted_by_workspace_id: acc.accepted_by_workspace_id,
                accepted_by_person_id: acc.accepted_by_person_id,
                accepted_at: acc.accepted_at,
            }
        }
        OraclePhase::Revoked => {
            let (rev_ws, rev_person, rev_at) =
                expected.revoked.expect("oracle revoked requires metadata");
            WorkspaceCollaborationPhase::Revoked {
                accepted: expected_acceptance.clone(),
                revoked_by_workspace_id: ws(rev_ws),
                revoked_by_person_id: person_id(rev_person),
                revoked_at: rev_at,
            }
        }
    };

    assert_eq!(record.collaboration_id(), &expected_cid);
    assert_eq!(record.pair().workspace_a_id(), &expected_a);
    assert_eq!(record.pair().workspace_b_id(), &expected_b);
    assert_eq!(record.proposed_by_side(), expected_proposer_side);
    assert_eq!(record.proposed_by_workspace_id(), &expected_proposer_ws);
    assert_eq!(record.proposed_by_person_id(), &expected_proposer_person);
    assert_eq!(record.created_at(), expected.created_at);
    assert_eq!(record.updated_at(), expected.updated_at);
    assert_eq!(record.state(), expected_state);
    assert_eq!(record.state_tag(), expected_tag);
    assert_eq!(record.is_terminal(), expected_terminal);
    assert_eq!(record.phase(), &expected_phase);

    let view = record.to_view();
    let encoded = encode_json(&view).unwrap();
    let decoded: WorkspaceCollaborationView = decode_json(&encoded).unwrap();
    assert_eq!(decoded, view);
    assert_eq!(decoded.collaboration_id(), &expected_cid);
    assert_eq!(decoded.workspace_a_id(), &expected_a);
    assert_eq!(decoded.workspace_b_id(), &expected_b);
    assert_eq!(decoded.state(), expected_state);
    assert_eq!(decoded.proposed_by_workspace_id(), &expected_proposer_ws);
    assert_eq!(decoded.proposed_by_person_id(), &expected_proposer_person);
    assert_eq!(
        decoded.accepted_by_workspace_id(),
        expected_acceptance
            .as_ref()
            .map(|a| &a.accepted_by_workspace_id)
    );
    assert_eq!(
        decoded.accepted_by_person_id(),
        expected_acceptance
            .as_ref()
            .map(|a| &a.accepted_by_person_id)
    );
    assert_eq!(
        decoded.accepted_at(),
        expected_acceptance.as_ref().map(|a| a.accepted_at)
    );
    assert_eq!(
        decoded.revoked_by_workspace_id().cloned(),
        expected.revoked.map(|(rev_ws, _, _)| ws(rev_ws))
    );
    assert_eq!(
        decoded.revoked_by_person_id().cloned(),
        expected
            .revoked
            .map(|(_, rev_person, _)| person_id(rev_person))
    );
    assert_eq!(
        decoded.revoked_at(),
        expected.revoked.map(|(_, _, rev_at)| rev_at)
    );
    assert_eq!(decoded.created_at(), expected.created_at);
    assert_eq!(decoded.updated_at(), expected.updated_at);
}

fn step_governance_propose(
    tc: &hegel::TestCase,
    reach: &GovernanceReach,
    state: &mut GovernanceState,
    caller: StepCaller,
    at: Timestamp,
) {
    let p = draw_ws(tc);
    let q = draw_ws(tc);
    let cid = collab_id(state.next_seq);
    let actual = propose_bilateral_collaboration(
        state.prod.values(),
        BilateralProposalInput {
            collaboration_id: cid,
            caller: caller.to_wire(),
            proposing_workspace_id: ws(p),
            peer_workspace_id: ws(q),
            at,
        },
    );

    if !caller.is_person {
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
        assert_record_and_view_match_oracle(state.prod.get(&key).unwrap(), existing);
        return;
    }

    let (record, effect) = actual.expect("oracle expects propose ok");
    assert_eq!(effect, WorkspaceCollaborationEffect::RecordProposed);
    let expected = OracleCollab {
        collab_seq: state.next_seq,
        low: key.0,
        high: key.1,
        proposer: p,
        proposed_by_person: caller.person_idx,
        created_at: at,
        updated_at: at,
        accepted: None,
        revoked: None,
        phase: OraclePhase::Proposed,
    };
    assert_record_and_view_match_oracle(&record, &expected);
    bump(if p < q {
        &reach.propose_ok_ordered
    } else {
        &reach.propose_ok_reversed
    });
    state.oracle.insert(key, expected);
    state.prod.insert(key, record);
    state.next_seq += 1;
}

fn step_governance_accept(
    tc: &hegel::TestCase,
    reach: &GovernanceReach,
    state: &mut GovernanceState,
    caller: StepCaller,
    at: Timestamp,
) {
    let keys: Vec<(usize, usize)> = state.oracle.keys().copied().collect();
    let key = keys[draw_index(tc, keys.len())];
    let acting = draw_ws(tc);
    let expected = state.oracle.get(&key).unwrap().clone();
    let current = state.prod.get(&key).unwrap();
    let actual = WorkspaceCollaborationMachine::transition(
        current,
        WorkspaceCollaborationEvent::Accept {
            caller: caller.to_wire(),
            accepting_workspace_id: ws(acting),
            at,
        },
    );

    if !caller.is_person {
        assert_eq!(
            actual,
            Err(TransitionError::Domain(
                WorkspaceCollaborationTransitionRefusal::PersonCallerRequired
            ))
        );
        assert_record_and_view_match_oracle(current, &expected);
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
        assert_record_and_view_match_oracle(current, &expected);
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
                assert_record_and_view_match_oracle(current, &expected);
                bump(&reach.accept_refused_proposer_self_approve);
            }
            OraclePhase::Proposed => {
                let (next, effects) = actual.expect("oracle expects accept ok");
                assert_eq!(effects, vec![WorkspaceCollaborationEffect::MarkActive]);
                let mut next_expected = expected;
                next_expected.phase = OraclePhase::Active;
                next_expected.updated_at = at;
                next_expected.accepted = Some((acting, caller.person_idx, at));
                assert_record_and_view_match_oracle(&next, &next_expected);
                bump(&reach.accept_ok_peer);
                state.oracle.insert(key, next_expected);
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
                assert_record_and_view_match_oracle(current, &expected);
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
                assert_record_and_view_match_oracle(current, &expected);
                bump(&reach.accept_refused_already_revoked);
            }
        }
    }
}

fn step_governance_revoke(
    tc: &hegel::TestCase,
    reach: &GovernanceReach,
    state: &mut GovernanceState,
    caller: StepCaller,
    at: Timestamp,
) {
    let keys: Vec<(usize, usize)> = state.oracle.keys().copied().collect();
    let key = keys[draw_index(tc, keys.len())];
    let acting = draw_ws(tc);
    let expected = state.oracle.get(&key).unwrap().clone();
    let current = state.prod.get(&key).unwrap();
    let actual = WorkspaceCollaborationMachine::transition(
        current,
        WorkspaceCollaborationEvent::Revoke {
            caller: caller.to_wire(),
            revoking_workspace_id: ws(acting),
            at,
        },
    );

    if !caller.is_person {
        assert_eq!(
            actual,
            Err(TransitionError::Domain(
                WorkspaceCollaborationTransitionRefusal::PersonCallerRequired
            ))
        );
        assert_record_and_view_match_oracle(current, &expected);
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
        assert_record_and_view_match_oracle(current, &expected);
        bump(&reach.revoke_refused_outsider_workspace);
    } else {
        match expected.phase {
            OraclePhase::Proposed => {
                let (next, effects) = actual.expect("oracle expects revoke from proposed ok");
                assert_eq!(effects, vec![WorkspaceCollaborationEffect::MarkRevoked]);
                let mut next_expected = expected.clone();
                next_expected.phase = OraclePhase::Revoked;
                next_expected.updated_at = at;
                next_expected.revoked = Some((acting, caller.person_idx, at));
                assert_record_and_view_match_oracle(&next, &next_expected);
                bump(if acting == expected.proposer {
                    &reach.revoke_ok_from_proposed_by_proposer
                } else {
                    &reach.revoke_ok_from_proposed_by_peer
                });
                state.oracle.insert(key, next_expected);
                state.prod.insert(key, next);
            }
            OraclePhase::Active => {
                let (next, effects) = actual.expect("oracle expects revoke from active ok");
                assert_eq!(effects, vec![WorkspaceCollaborationEffect::MarkRevoked]);
                let mut next_expected = expected.clone();
                next_expected.phase = OraclePhase::Revoked;
                next_expected.updated_at = at;
                next_expected.revoked = Some((acting, caller.person_idx, at));
                assert_record_and_view_match_oracle(&next, &next_expected);
                bump(if acting == expected.low {
                    &reach.revoke_ok_from_active_by_side_a
                } else {
                    &reach.revoke_ok_from_active_by_side_b
                });
                state.oracle.insert(key, next_expected);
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
                assert_record_and_view_match_oracle(current, &expected);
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
            let caller = StepCaller {
                is_person: tc.draw(gs::integers::<u8>().max_value(4)) != 0,
                person_idx: usize::from(tc.draw(gs::integers::<u8>().max_value(3))),
            };
            let action = if state.prod.is_empty() {
                0_u8
            } else {
                tc.draw(gs::integers::<u8>().max_value(2))
            };
            match action {
                0 => step_governance_propose(&tc, &reach, &mut state, caller, at),
                1 => step_governance_accept(&tc, &reach, &mut state, caller, at),
                _ => step_governance_revoke(&tc, &reach, &mut state, caller, at),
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
