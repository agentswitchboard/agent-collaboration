//! Exhaustive table and unit tests for `WorkspaceCollaborationMachine` and `propose_bilateral_collaboration`.
use super::{
    BilateralProposalInput, WorkspaceCollaborationEffect, WorkspaceCollaborationEvent,
    WorkspaceCollaborationMachine, WorkspaceCollaborationRecord,
    WorkspaceCollaborationTransitionRefusal, propose_bilateral_collaboration,
};
use crate::fixtures::id;
use state_machine_core::{
    RefusalTag, StateMachine, StateTag, TransitionError, check_state_machine_transitions,
};
use workspace_model::workspace_collaboration_wire::{
    CollaborationCaller, SessionRef, WorkspaceCollaborationRefusal, WorkspaceCollaborationState,
    WorkspaceCollaborationView, WorkspaceCollaborationViewParts,
};
use workspace_model::{PersonId, Timestamp, WorkspaceCollaborationId, WorkspaceId, encode_json};

fn ts(rfc3339: &str) -> Timestamp {
    rfc3339.parse().unwrap()
}

fn person(n: u32) -> CollaborationCaller {
    CollaborationCaller::Person {
        person_id: id::<PersonId>(n),
    }
}

fn session_caller() -> CollaborationCaller {
    CollaborationCaller::Session {
        session: SessionRef {
            machine_id: id(90),
            session_id: "codex/session-1".parse().unwrap(),
        },
    }
}

fn proposed(
    collab: u32,
    proposing: WorkspaceId,
    peer: WorkspaceId,
) -> WorkspaceCollaborationRecord {
    let (record, effect) = WorkspaceCollaborationRecord::propose(BilateralProposalInput {
        collaboration_id: id(collab),
        caller: person(10),
        proposing_workspace_id: proposing,
        peer_workspace_id: peer,
        at: ts("2026-12-03T10:00:00Z"),
    })
    .unwrap();
    assert_eq!(effect, WorkspaceCollaborationEffect::RecordProposed);
    record
}

#[test]
fn reducer_matches_declared_transition_table_exhaustively() {
    let ws_a: WorkspaceId = id(1);
    let ws_b: WorkspaceId = id(2);
    let ws_c: WorkspaceId = id(3);

    let prop_from_a = proposed(100, ws_a.clone(), ws_b.clone());
    let prop_from_b = proposed(101, ws_b.clone(), ws_a.clone());

    let (active_from_a, _) = WorkspaceCollaborationMachine::transition(
        &prop_from_a,
        WorkspaceCollaborationEvent::Accept {
            caller: person(20),
            accepting_workspace_id: ws_b.clone(),
            at: ts("2026-12-03T10:05:00Z"),
        },
    )
    .unwrap();
    let (revoked_from_prop, _) = WorkspaceCollaborationMachine::transition(
        &prop_from_a,
        WorkspaceCollaborationEvent::Revoke {
            caller: person(10),
            revoking_workspace_id: ws_a.clone(),
            at: ts("2026-12-03T10:06:00Z"),
        },
    )
    .unwrap();
    let (revoked_from_active, _) = WorkspaceCollaborationMachine::transition(
        &active_from_a,
        WorkspaceCollaborationEvent::Revoke {
            caller: person(20),
            revoking_workspace_id: ws_b.clone(),
            at: ts("2026-12-03T10:10:00Z"),
        },
    )
    .unwrap();

    let states = [
        prop_from_a,
        prop_from_b,
        active_from_a,
        revoked_from_prop,
        revoked_from_active,
    ];
    let callers = [person(10), person(20), session_caller()];
    let workspaces = [ws_a, ws_b, ws_c];

    let mut cases = Vec::new();
    for state in &states {
        for caller in &callers {
            for ws in &workspaces {
                cases.push((
                    state.clone(),
                    WorkspaceCollaborationEvent::Accept {
                        caller: caller.clone(),
                        accepting_workspace_id: ws.clone(),
                        at: ts("2026-12-03T11:00:00Z"),
                    },
                ));
                cases.push((
                    state.clone(),
                    WorkspaceCollaborationEvent::Revoke {
                        caller: caller.clone(),
                        revoking_workspace_id: ws.clone(),
                        at: ts("2026-12-03T11:05:00Z"),
                    },
                ));
            }
        }
    }

    assert_eq!(
        check_state_machine_transitions::<WorkspaceCollaborationMachine>(cases),
        Ok(())
    );
}

#[test]
fn governance_rules_enforce_dual_approval_terminal_revocation_and_pair_uniqueness() {
    let ws_a: WorkspaceId = id(1);
    let ws_b: WorkspaceId = id(2);
    let ws_c: WorkspaceId = id(3);
    let collab_1: WorkspaceCollaborationId = id(100);
    let collab_2: WorkspaceCollaborationId = id(101);

    // Non-person proposal refused
    assert_eq!(
        propose_bilateral_collaboration(
            std::iter::empty(),
            BilateralProposalInput {
                collaboration_id: collab_1.clone(),
                caller: session_caller(),
                proposing_workspace_id: ws_a.clone(),
                peer_workspace_id: ws_b.clone(),
                at: ts("2026-12-03T10:00:00Z"),
            },
        ),
        Err(WorkspaceCollaborationRefusal::PersonCallerRequired {})
    );

    // Self-collaboration refused
    assert_eq!(
        propose_bilateral_collaboration(
            std::iter::empty(),
            BilateralProposalInput {
                collaboration_id: collab_1.clone(),
                caller: person(10),
                proposing_workspace_id: ws_a.clone(),
                peer_workspace_id: ws_a.clone(),
                at: ts("2026-12-03T10:00:00Z"),
            },
        ),
        Err(WorkspaceCollaborationRefusal::SameWorkspaceNotAllowed {
            workspace_id: ws_a.clone(),
        })
    );

    // Reversed proposal (B -> A) canonicalizes to (A, B)
    let (record_proposed, effect) = propose_bilateral_collaboration(
        std::iter::empty(),
        BilateralProposalInput {
            collaboration_id: collab_1.clone(),
            caller: person(10),
            proposing_workspace_id: ws_b.clone(),
            peer_workspace_id: ws_a.clone(),
            at: ts("2026-12-03T10:00:00Z"),
        },
    )
    .unwrap();
    assert_eq!(effect, WorkspaceCollaborationEffect::RecordProposed);
    assert_eq!(record_proposed.pair().workspace_a_id(), &ws_a);
    assert_eq!(record_proposed.pair().workspace_b_id(), &ws_b);
    assert_eq!(record_proposed.proposed_by_workspace_id(), &ws_b);
    assert_eq!(record_proposed.state_tag(), "proposed");
    assert!(!record_proposed.is_terminal());

    // Duplicate proposal in both (B, A) and (A, B) refused while Proposed
    for (p, peer) in [(&ws_b, &ws_a), (&ws_a, &ws_b)] {
        assert_eq!(
            propose_bilateral_collaboration(
                Some(&record_proposed),
                BilateralProposalInput {
                    collaboration_id: collab_2.clone(),
                    caller: person(20),
                    proposing_workspace_id: p.clone(),
                    peer_workspace_id: peer.clone(),
                    at: ts("2026-12-03T10:01:00Z"),
                },
            ),
            Err(
                WorkspaceCollaborationRefusal::CollaborationAlreadyProposed {
                    collaboration_id: collab_1.clone(),
                }
            )
        );
    }

    // Proposer cannot self-approve
    assert_eq!(
        WorkspaceCollaborationMachine::transition(
            &record_proposed,
            WorkspaceCollaborationEvent::Accept {
                caller: person(11),
                accepting_workspace_id: ws_b.clone(),
                at: ts("2026-12-03T10:02:00Z"),
            },
        ),
        Err(TransitionError::Domain(
            WorkspaceCollaborationTransitionRefusal::ProposerCannotSelfApprove {
                proposing_workspace_id: ws_b.clone(),
            }
        ))
    );

    // Outsider workspace refused
    assert_eq!(
        WorkspaceCollaborationMachine::transition(
            &record_proposed,
            WorkspaceCollaborationEvent::Accept {
                caller: person(12),
                accepting_workspace_id: ws_c.clone(),
                at: ts("2026-12-03T10:02:00Z"),
            },
        ),
        Err(TransitionError::Domain(
            WorkspaceCollaborationTransitionRefusal::WorkspaceNotInPair {
                workspace_id: ws_c.clone(),
            }
        ))
    );

    // Non-person accept refused
    assert_eq!(
        WorkspaceCollaborationMachine::transition(
            &record_proposed,
            WorkspaceCollaborationEvent::Accept {
                caller: session_caller(),
                accepting_workspace_id: ws_a.clone(),
                at: ts("2026-12-03T10:02:00Z"),
            },
        ),
        Err(TransitionError::Domain(
            WorkspaceCollaborationTransitionRefusal::PersonCallerRequired
        ))
    );

    // Peer workspace accepts -> Active
    let (record_active, active_effects) = WorkspaceCollaborationMachine::transition(
        &record_proposed,
        WorkspaceCollaborationEvent::Accept {
            caller: person(20),
            accepting_workspace_id: ws_a.clone(),
            at: ts("2026-12-03T10:05:00Z"),
        },
    )
    .unwrap();
    assert_eq!(
        active_effects,
        vec![WorkspaceCollaborationEffect::MarkActive]
    );
    assert_eq!(record_active.state(), WorkspaceCollaborationState::Active);
    assert!(!record_active.is_terminal());

    // Duplicate proposal refused while Active
    assert_eq!(
        propose_bilateral_collaboration(
            Some(&record_active),
            BilateralProposalInput {
                collaboration_id: collab_2.clone(),
                caller: person(20),
                proposing_workspace_id: ws_a.clone(),
                peer_workspace_id: ws_b.clone(),
                at: ts("2026-12-03T10:06:00Z"),
            },
        ),
        Err(WorkspaceCollaborationRefusal::CollaborationAlreadyActive {
            collaboration_id: collab_1.clone(),
        })
    );

    // Second accept while Active refused
    assert_eq!(
        WorkspaceCollaborationMachine::transition(
            &record_active,
            WorkspaceCollaborationEvent::Accept {
                caller: person(20),
                accepting_workspace_id: ws_a.clone(),
                at: ts("2026-12-03T10:06:00Z"),
            },
        ),
        Err(TransitionError::Domain(
            WorkspaceCollaborationTransitionRefusal::CollaborationAlreadyActive {
                collaboration_id: collab_1.clone(),
            }
        ))
    );

    // Revoke from Active -> strictly terminal Revoked
    let (record_revoked, revoke_effects) = WorkspaceCollaborationMachine::transition(
        &record_active,
        WorkspaceCollaborationEvent::Revoke {
            caller: person(10),
            revoking_workspace_id: ws_b.clone(),
            at: ts("2026-12-03T10:10:00Z"),
        },
    )
    .unwrap();
    assert_eq!(
        revoke_effects,
        vec![WorkspaceCollaborationEffect::MarkRevoked]
    );
    assert_eq!(record_revoked.state(), WorkspaceCollaborationState::Revoked);
    assert!(record_revoked.is_terminal());

    // Terminal Revoked refuses Accept, Revoke, and re-propose
    assert_eq!(
        WorkspaceCollaborationMachine::transition(
            &record_revoked,
            WorkspaceCollaborationEvent::Accept {
                caller: person(20),
                accepting_workspace_id: ws_a.clone(),
                at: ts("2026-12-03T10:11:00Z"),
            },
        ),
        Err(TransitionError::Domain(
            WorkspaceCollaborationTransitionRefusal::CollaborationAlreadyRevoked {
                collaboration_id: collab_1.clone(),
            }
        ))
    );
    assert_eq!(
        WorkspaceCollaborationMachine::transition(
            &record_revoked,
            WorkspaceCollaborationEvent::Revoke {
                caller: person(20),
                revoking_workspace_id: ws_a.clone(),
                at: ts("2026-12-03T10:12:00Z"),
            },
        ),
        Err(TransitionError::Domain(
            WorkspaceCollaborationTransitionRefusal::CollaborationAlreadyRevoked {
                collaboration_id: collab_1.clone(),
            }
        ))
    );
    assert_eq!(
        propose_bilateral_collaboration(
            Some(&record_revoked),
            BilateralProposalInput {
                collaboration_id: collab_2,
                caller: person(10),
                proposing_workspace_id: ws_a.clone(),
                peer_workspace_id: ws_b.clone(),
                at: ts("2026-12-03T10:13:00Z"),
            },
        ),
        Err(WorkspaceCollaborationRefusal::CollaborationAlreadyRevoked {
            collaboration_id: collab_1.clone(),
        })
    );

    // Every phase converts to a validated wire view whose fields match and encode to JSON cleanly.
    let expected_views = [
        WorkspaceCollaborationView::try_from(WorkspaceCollaborationViewParts {
            collaboration_id: collab_1.clone(),
            workspace_a_id: ws_a.clone(),
            workspace_b_id: ws_b.clone(),
            state: WorkspaceCollaborationState::Proposed,
            proposed_by_workspace_id: ws_b.clone(),
            proposed_by_person_id: id(10),
            accepted_by_workspace_id: None,
            accepted_by_person_id: None,
            accepted_at: None,
            revoked_by_workspace_id: None,
            revoked_by_person_id: None,
            revoked_at: None,
            created_at: ts("2026-12-03T10:00:00Z"),
            updated_at: ts("2026-12-03T10:00:00Z"),
        })
        .unwrap(),
        WorkspaceCollaborationView::try_from(WorkspaceCollaborationViewParts {
            collaboration_id: collab_1.clone(),
            workspace_a_id: ws_a.clone(),
            workspace_b_id: ws_b.clone(),
            state: WorkspaceCollaborationState::Active,
            proposed_by_workspace_id: ws_b.clone(),
            proposed_by_person_id: id(10),
            accepted_by_workspace_id: Some(ws_a.clone()),
            accepted_by_person_id: Some(id(20)),
            accepted_at: Some(ts("2026-12-03T10:05:00Z")),
            revoked_by_workspace_id: None,
            revoked_by_person_id: None,
            revoked_at: None,
            created_at: ts("2026-12-03T10:00:00Z"),
            updated_at: ts("2026-12-03T10:05:00Z"),
        })
        .unwrap(),
        WorkspaceCollaborationView::try_from(WorkspaceCollaborationViewParts {
            collaboration_id: collab_1.clone(),
            workspace_a_id: ws_a.clone(),
            workspace_b_id: ws_b.clone(),
            state: WorkspaceCollaborationState::Revoked,
            proposed_by_workspace_id: ws_b.clone(),
            proposed_by_person_id: id(10),
            accepted_by_workspace_id: Some(ws_a),
            accepted_by_person_id: Some(id(20)),
            accepted_at: Some(ts("2026-12-03T10:05:00Z")),
            revoked_by_workspace_id: Some(ws_b.clone()),
            revoked_by_person_id: Some(id(10)),
            revoked_at: Some(ts("2026-12-03T10:10:00Z")),
            created_at: ts("2026-12-03T10:00:00Z"),
            updated_at: ts("2026-12-03T10:10:00Z"),
        })
        .unwrap(),
    ];
    for (record, expected_view) in [&record_proposed, &record_active, &record_revoked]
        .into_iter()
        .zip(expected_views)
    {
        let view = record.to_view();
        assert_eq!(view, expected_view);
        let hydrated = WorkspaceCollaborationRecord::try_from(view.clone()).unwrap();
        assert_eq!(&hydrated, record);
        let encoded = encode_json(&view).unwrap();
        let decoded: WorkspaceCollaborationView = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, view);
    }

    // Refusal tags & wire conversions stay aligned.
    for (local, expected_tag, expected_wire) in [
        (
            WorkspaceCollaborationTransitionRefusal::PersonCallerRequired,
            "personCallerRequired",
            WorkspaceCollaborationRefusal::PersonCallerRequired {},
        ),
        (
            WorkspaceCollaborationTransitionRefusal::WorkspaceNotInPair {
                workspace_id: ws_c.clone(),
            },
            "workspaceNotInPair",
            WorkspaceCollaborationRefusal::WorkspaceNotInPair { workspace_id: ws_c },
        ),
        (
            WorkspaceCollaborationTransitionRefusal::ProposerCannotSelfApprove {
                proposing_workspace_id: ws_b.clone(),
            },
            "proposerCannotSelfApprove",
            WorkspaceCollaborationRefusal::ProposerCannotSelfApprove {
                proposing_workspace_id: ws_b,
            },
        ),
        (
            WorkspaceCollaborationTransitionRefusal::CollaborationAlreadyActive {
                collaboration_id: collab_1.clone(),
            },
            "collaborationAlreadyActive",
            WorkspaceCollaborationRefusal::CollaborationAlreadyActive {
                collaboration_id: collab_1.clone(),
            },
        ),
        (
            WorkspaceCollaborationTransitionRefusal::CollaborationAlreadyRevoked {
                collaboration_id: collab_1.clone(),
            },
            "collaborationAlreadyRevoked",
            WorkspaceCollaborationRefusal::CollaborationAlreadyRevoked {
                collaboration_id: collab_1,
            },
        ),
    ] {
        assert_eq!(local.refusal_tag(), expected_tag);
        assert_eq!(WorkspaceCollaborationRefusal::from(local), expected_wire);
    }
}
