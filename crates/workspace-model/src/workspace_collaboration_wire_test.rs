//! Tier 1 wire contract tests for bilateral workspace collaboration:
//! round-trip Serde, `deny_unknown_fields` on every struct and variant (including `{}`),
//! strict cross-field view decoding refusals, `From<&Caller>`, and JSON Schema checks.
use super::{
    CanonicalWorkspacePair, CollaborationCaller, CollaborationPageLimit, CollaborationSide,
    DEFAULT_COLLABORATION_PAGE_LIMIT, MAX_COLLABORATION_PAGE_LIMIT, SharedThreadInvitationView,
    SharedThreadInvitationViewError, SharedThreadInvitationViewParts, WorkspaceCollaborationAnswer,
    WorkspaceCollaborationCommand, WorkspaceCollaborationOperation, WorkspaceCollaborationRefusal,
    WorkspaceCollaborationResult, WorkspaceCollaborationState, WorkspaceCollaborationView,
    WorkspaceCollaborationViewError, WorkspaceCollaborationViewParts, WorkspacePairError,
};
use crate::Caller;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use workspace_ids::{MachineId, PersonId, SessionId, SessionRef, WorkspaceId};

const WS_A: &str = "019f0000-0000-7000-8000-000000000001";
const WS_B: &str = "019f0000-0000-7000-8000-000000000002";
const WS_C: &str = "019f0000-0000-7000-8000-000000000003";
const COLLAB: &str = "019f0000-0000-7000-8000-000000000010";
const REQ: &str = "019f0000-0000-7000-8000-000000000020";
const THREAD: &str = "019f0000-0000-7000-8000-000000000030";
const PERSON_A: &str = "019f0000-0000-7000-8000-000000000041";
const PERSON_B: &str = "019f0000-0000-7000-8000-000000000042";
const MACHINE: &str = "019f0000-0000-7000-8000-000000000050";

const T0: &str = "2026-12-03T10:00:00Z";
const T1: &str = "2026-12-03T10:05:00Z";
const T2: &str = "2026-12-03T10:10:00Z";

fn assert_round_trip_and_deny_unknown<T>(wire: Value)
where
    T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug,
{
    let decoded: T = serde_json::from_value(wire.clone())
        .unwrap_or_else(|err| panic!("expected valid decode for {wire}: {err}"));
    assert_eq!(serde_json::to_value(&decoded).unwrap(), wire);
    let mut with_extra = wire.clone();
    with_extra
        .as_object_mut()
        .expect("wire fixture must be a JSON object")
        .insert("unexpectedField".to_owned(), json!(true));
    assert!(
        serde_json::from_value::<T>(with_extra).is_err(),
        "unknown field must be rejected for {wire}"
    );
}

fn proposed_view_wire() -> Value {
    json!({
        "collaborationId": COLLAB,
        "workspaceAId": WS_A,
        "workspaceBId": WS_B,
        "state": "proposed",
        "proposedByWorkspaceId": WS_A,
        "proposedByPersonId": PERSON_A,
        "acceptedByWorkspaceId": null,
        "acceptedByPersonId": null,
        "acceptedAt": null,
        "revokedByWorkspaceId": null,
        "revokedByPersonId": null,
        "revokedAt": null,
        "createdAt": T0,
        "updatedAt": T0,
    })
}

fn active_view_wire() -> Value {
    json!({
        "collaborationId": COLLAB,
        "workspaceAId": WS_A,
        "workspaceBId": WS_B,
        "state": "active",
        "proposedByWorkspaceId": WS_A,
        "proposedByPersonId": PERSON_A,
        "acceptedByWorkspaceId": WS_B,
        "acceptedByPersonId": PERSON_B,
        "acceptedAt": T1,
        "revokedByWorkspaceId": null,
        "revokedByPersonId": null,
        "revokedAt": null,
        "createdAt": T0,
        "updatedAt": T1,
    })
}

fn revoked_from_proposed_view_wire() -> Value {
    json!({
        "collaborationId": COLLAB,
        "workspaceAId": WS_A,
        "workspaceBId": WS_B,
        "state": "revoked",
        "proposedByWorkspaceId": WS_B,
        "proposedByPersonId": PERSON_B,
        "acceptedByWorkspaceId": null,
        "acceptedByPersonId": null,
        "acceptedAt": null,
        "revokedByWorkspaceId": WS_A,
        "revokedByPersonId": PERSON_A,
        "revokedAt": T1,
        "createdAt": T0,
        "updatedAt": T1,
    })
}

fn revoked_from_active_view_wire() -> Value {
    json!({
        "collaborationId": COLLAB,
        "workspaceAId": WS_A,
        "workspaceBId": WS_B,
        "state": "revoked",
        "proposedByWorkspaceId": WS_A,
        "proposedByPersonId": PERSON_A,
        "acceptedByWorkspaceId": WS_B,
        "acceptedByPersonId": PERSON_B,
        "acceptedAt": T1,
        "revokedByWorkspaceId": WS_A,
        "revokedByPersonId": PERSON_A,
        "revokedAt": T2,
        "createdAt": T0,
        "updatedAt": T2,
    })
}

fn shared_thread_view_wire() -> Value {
    json!({
        "hostWorkspaceId": WS_A,
        "threadId": THREAD,
        "invitedWorkspaceId": WS_B,
        "collaborationId": COLLAB,
        "invitedByPersonId": PERSON_A,
        "invitedAt": T1,
    })
}

#[test]
fn state_and_side_wire_and_stored_spellings_match_0017_migration() {
    for (state, word) in [
        (WorkspaceCollaborationState::Proposed, "proposed"),
        (WorkspaceCollaborationState::Active, "active"),
        (WorkspaceCollaborationState::Revoked, "revoked"),
    ] {
        assert_eq!(state.as_str(), word);
        assert_eq!(WorkspaceCollaborationState::from_stored(word), Some(state));
        assert_eq!(serde_json::to_value(state).unwrap(), json!(word));
        assert_eq!(
            serde_json::from_value::<WorkspaceCollaborationState>(json!(word)).unwrap(),
            state
        );
    }
    assert_eq!(WorkspaceCollaborationState::from_stored("pending"), None);
    assert_eq!(WorkspaceCollaborationState::from_stored("ACTIVE"), None);
    assert_eq!(CollaborationSide::SideA.peer(), CollaborationSide::SideB);
    assert_eq!(CollaborationSide::SideB.peer(), CollaborationSide::SideA);
    assert_eq!(
        serde_json::to_value(CollaborationSide::SideA).unwrap(),
        json!("sideA")
    );
    assert_eq!(
        serde_json::to_value(CollaborationSide::SideB).unwrap(),
        json!("sideB")
    );
}

#[test]
fn canonical_workspace_pair_orders_and_rejects_self_or_reversed_decode() {
    let a: WorkspaceId = WS_A.parse().unwrap();
    let b: WorkspaceId = WS_B.parse().unwrap();
    let c: WorkspaceId = WS_C.parse().unwrap();

    let ordered = CanonicalWorkspacePair::new(a.clone(), b.clone()).unwrap();
    let reversed = CanonicalWorkspacePair::new(b.clone(), a.clone()).unwrap();
    assert_eq!(ordered, reversed);
    assert_eq!(ordered.workspace_a_id(), &a);
    assert_eq!(ordered.workspace_b_id(), &b);
    assert!(ordered.contains(&a));
    assert!(ordered.contains(&b));
    assert!(!ordered.contains(&c));
    assert_eq!(ordered.peer_of(&a), Some(&b));
    assert_eq!(ordered.peer_of(&b), Some(&a));
    assert_eq!(ordered.peer_of(&c), None);
    assert_eq!(ordered.side_of(&a), Some(CollaborationSide::SideA));
    assert_eq!(ordered.side_of(&b), Some(CollaborationSide::SideB));
    assert_eq!(ordered.side_of(&c), None);

    assert_eq!(
        CanonicalWorkspacePair::new(a.clone(), a.clone()),
        Err(WorkspacePairError::SameWorkspace)
    );
    assert_eq!(
        CanonicalWorkspacePair::from_ordered(a.clone(), a.clone()),
        Err(WorkspacePairError::SameWorkspace)
    );
    assert_eq!(
        CanonicalWorkspacePair::from_ordered(b, a),
        Err(WorkspacePairError::NonCanonicalOrder)
    );

    assert_round_trip_and_deny_unknown::<CanonicalWorkspacePair>(json!({
        "workspaceAId": WS_A,
        "workspaceBId": WS_B,
    }));
    assert!(
        serde_json::from_value::<CanonicalWorkspacePair>(json!({
            "workspaceAId": WS_A,
            "workspaceBId": WS_A,
        }))
        .is_err()
    );
    assert!(
        serde_json::from_value::<CanonicalWorkspacePair>(json!({
            "workspaceAId": WS_B,
            "workspaceBId": WS_A,
        }))
        .is_err()
    );
}

#[test]
fn page_limit_enforces_bounds_and_default() {
    assert_eq!(
        CollaborationPageLimit::default().get(),
        DEFAULT_COLLABORATION_PAGE_LIMIT
    );
    assert_eq!(CollaborationPageLimit::new(1).unwrap().get(), 1);
    assert_eq!(
        CollaborationPageLimit::new(MAX_COLLABORATION_PAGE_LIMIT)
            .unwrap()
            .get(),
        100
    );
    assert!(CollaborationPageLimit::new(0).is_err());
    assert!(CollaborationPageLimit::new(101).is_err());
    assert!(serde_json::from_value::<CollaborationPageLimit>(json!(0)).is_err());
    assert!(serde_json::from_value::<CollaborationPageLimit>(json!(101)).is_err());
    assert_eq!(
        serde_json::from_value::<CollaborationPageLimit>(json!(25)).unwrap(),
        CollaborationPageLimit::new(25).unwrap()
    );
}

#[test]
fn caller_round_trips_denies_unknown_fields_and_converts_from_workspace_caller() {
    assert_round_trip_and_deny_unknown::<CollaborationCaller>(json!({
        "kind": "person",
        "personId": PERSON_A,
    }));
    assert_round_trip_and_deny_unknown::<CollaborationCaller>(json!({
        "kind": "session",
        "session": {
            "machineId": MACHINE,
            "sessionId": "codex/session-1",
        },
    }));

    let machine_id: MachineId = MACHINE.parse().unwrap();
    let person_id: PersonId = PERSON_A.parse().unwrap();
    let session = SessionRef {
        machine_id: machine_id.clone(),
        session_id: SessionId::try_from("codex/session-1".to_owned()).unwrap(),
    };
    assert_eq!(
        CollaborationCaller::from(&Caller::Person {
            machine_id,
            person_id: person_id.clone(),
        }),
        CollaborationCaller::Person { person_id }
    );
    assert_eq!(
        CollaborationCaller::from(&Caller::Session(session.clone())),
        CollaborationCaller::Session { session }
    );
}

#[test]
fn every_command_and_operation_round_trips_and_denies_unknown_fields() {
    let operations = [
        json!({
            "kind": "propose",
            "requestId": REQ,
            "proposingWorkspaceId": WS_A,
            "peerWorkspaceId": WS_B,
        }),
        json!({
            "kind": "accept",
            "requestId": REQ,
            "collaborationId": COLLAB,
            "acceptingWorkspaceId": WS_B,
        }),
        json!({
            "kind": "revoke",
            "requestId": REQ,
            "collaborationId": COLLAB,
            "revokingWorkspaceId": WS_A,
        }),
        json!({
            "kind": "list",
            "workspaceId": WS_A,
            "state": "active",
            "limit": 25,
            "afterCollaborationId": COLLAB,
        }),
        json!({
            "kind": "inviteWorkspaceToThread",
            "requestId": REQ,
            "hostWorkspaceId": WS_A,
            "threadId": THREAD,
            "invitedWorkspaceId": WS_B,
        }),
        json!({
            "kind": "revokeSharedThreadInvitation",
            "requestId": REQ,
            "hostWorkspaceId": WS_A,
            "threadId": THREAD,
            "invitedWorkspaceId": WS_B,
        }),
        json!({
            "kind": "listSharedThreads",
            "workspaceId": WS_A,
            "peerWorkspaceId": WS_B,
            "limit": 10,
            "after": {
                "threadId": THREAD,
                "hostWorkspaceId": WS_A,
                "invitedWorkspaceId": WS_B,
            },
        }),
    ];

    for op in operations {
        assert_round_trip_and_deny_unknown::<WorkspaceCollaborationOperation>(op.clone());
        assert_round_trip_and_deny_unknown::<WorkspaceCollaborationCommand>(json!({
            "caller": { "kind": "person", "personId": PERSON_A },
            "operation": op,
        }));
    }

    // List defaults apply when optional fields are omitted.
    let list: WorkspaceCollaborationOperation =
        serde_json::from_value(json!({"kind": "list", "workspaceId": WS_A})).unwrap();
    assert_eq!(
        list,
        WorkspaceCollaborationOperation::List {
            workspace_id: WS_A.parse().unwrap(),
            state: None,
            limit: CollaborationPageLimit::default(),
            after_collaboration_id: None,
        }
    );

    let shared: WorkspaceCollaborationOperation =
        serde_json::from_value(json!({"kind": "listSharedThreads", "workspaceId": WS_A})).unwrap();
    assert_eq!(
        shared,
        WorkspaceCollaborationOperation::ListSharedThreads {
            workspace_id: WS_A.parse().unwrap(),
            peer_workspace_id: None,
            limit: CollaborationPageLimit::default(),
            after: None,
        }
    );

    assert!(
        serde_json::from_value::<WorkspaceCollaborationOperation>(json!({
            "kind": "list",
            "workspaceId": WS_A,
            "limit": 0,
        }))
        .is_err()
    );
    assert!(
        serde_json::from_value::<WorkspaceCollaborationOperation>(json!({
            "kind": "listSharedThreads",
            "workspaceId": WS_A,
            "limit": 101,
        }))
        .is_err()
    );
}

#[test]
fn valid_views_round_trip_and_deny_unknown_fields() {
    for wire in [
        proposed_view_wire(),
        active_view_wire(),
        revoked_from_proposed_view_wire(),
        revoked_from_active_view_wire(),
    ] {
        assert_round_trip_and_deny_unknown::<WorkspaceCollaborationView>(wire);
    }
    assert_round_trip_and_deny_unknown::<SharedThreadInvitationView>(shared_thread_view_wire());
}

#[test]
fn invalid_collaboration_views_are_rejected_with_exact_errors() {
    let check = |mut wire: Value, expected: WorkspaceCollaborationViewError| {
        let parts: WorkspaceCollaborationViewParts = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(
            WorkspaceCollaborationView::try_from(parts),
            Err(expected),
            "{wire}"
        );
        assert!(
            serde_json::from_value::<WorkspaceCollaborationView>(wire.take()).is_err(),
            "serde decode must fail for {expected:?}"
        );
    };

    // Self-pair
    let mut self_pair = proposed_view_wire();
    self_pair["workspaceBId"] = json!(WS_A);
    check(
        self_pair,
        WorkspaceCollaborationViewError::InvalidPair(WorkspacePairError::SameWorkspace),
    );

    // Reversed pair
    let mut reversed = proposed_view_wire();
    reversed["workspaceAId"] = json!(WS_B);
    reversed["workspaceBId"] = json!(WS_A);
    check(
        reversed,
        WorkspaceCollaborationViewError::InvalidPair(WorkspacePairError::NonCanonicalOrder),
    );

    // Proposer not in pair
    let mut bad_proposer = proposed_view_wire();
    bad_proposer["proposedByWorkspaceId"] = json!(WS_C);
    check(
        bad_proposer,
        WorkspaceCollaborationViewError::ProposerNotInPair,
    );

    // Proposer self-approval
    let mut self_approve = active_view_wire();
    self_approve["acceptedByWorkspaceId"] = json!(WS_A);
    check(
        self_approve,
        WorkspaceCollaborationViewError::ProposerCannotSelfApprove,
    );

    // Acceptor not in pair
    let mut bad_acceptor = active_view_wire();
    bad_acceptor["acceptedByWorkspaceId"] = json!(WS_C);
    check(
        bad_acceptor,
        WorkspaceCollaborationViewError::AcceptorNotInPair,
    );

    // Incomplete acceptance metadata
    let mut partial_accept = active_view_wire();
    partial_accept["acceptedAt"] = Value::Null;
    check(
        partial_accept,
        WorkspaceCollaborationViewError::IncompleteAcceptanceMetadata,
    );

    // Incomplete revocation metadata
    let mut partial_revoke = revoked_from_active_view_wire();
    partial_revoke["revokedByPersonId"] = Value::Null;
    check(
        partial_revoke,
        WorkspaceCollaborationViewError::IncompleteRevocationMetadata,
    );

    // Revoker not in pair
    let mut bad_revoker = revoked_from_active_view_wire();
    bad_revoker["revokedByWorkspaceId"] = json!(WS_C);
    check(
        bad_revoker,
        WorkspaceCollaborationViewError::RevokerNotInPair,
    );

    // Proposed with acceptance
    let mut proposed_with_accept = active_view_wire();
    proposed_with_accept["state"] = json!("proposed");
    check(
        proposed_with_accept,
        WorkspaceCollaborationViewError::ProposedCannotHaveAcceptance,
    );

    // Proposed with revocation
    let mut proposed_with_revoke = revoked_from_proposed_view_wire();
    proposed_with_revoke["state"] = json!("proposed");
    check(
        proposed_with_revoke,
        WorkspaceCollaborationViewError::ProposedCannotHaveRevocation,
    );

    // Active without acceptance
    let mut active_without_accept = proposed_view_wire();
    active_without_accept["state"] = json!("active");
    check(
        active_without_accept,
        WorkspaceCollaborationViewError::ActiveRequiresAcceptance,
    );

    // Active with revocation
    let mut active_with_revoke = revoked_from_active_view_wire();
    active_with_revoke["state"] = json!("active");
    check(
        active_with_revoke,
        WorkspaceCollaborationViewError::ActiveCannotHaveRevocation,
    );

    // Revoked without revocation metadata
    let mut revoked_without_meta = active_view_wire();
    revoked_without_meta["state"] = json!("revoked");
    check(
        revoked_without_meta,
        WorkspaceCollaborationViewError::RevokedRequiresRevocation,
    );

    // SharedThreadInvitationView with host == invited
    let mut same_host_invited = shared_thread_view_wire();
    same_host_invited["invitedWorkspaceId"] = json!(WS_A);
    let parts: SharedThreadInvitationViewParts =
        serde_json::from_value(same_host_invited.clone()).unwrap();
    assert_eq!(
        SharedThreadInvitationView::try_from(parts),
        Err(SharedThreadInvitationViewError::SameWorkspaceNotAllowed)
    );
    assert!(serde_json::from_value::<SharedThreadInvitationView>(same_host_invited).is_err());
}

#[test]
fn every_answer_refusal_and_result_round_trips_and_denies_unknown_fields() {
    let answers = [
        json!({
            "kind": "proposed",
            "requestId": REQ,
            "collaboration": proposed_view_wire(),
        }),
        json!({
            "kind": "accepted",
            "requestId": REQ,
            "collaboration": active_view_wire(),
        }),
        json!({
            "kind": "revoked",
            "requestId": REQ,
            "collaboration": revoked_from_active_view_wire(),
        }),
        json!({
            "kind": "listed",
            "limit": 50,
            "afterCollaborationId": null,
            "collaborations": [proposed_view_wire(), active_view_wire()],
            "nextAfterCollaborationId": COLLAB,
        }),
        json!({
            "kind": "sharedThreadInvited",
            "requestId": REQ,
            "invitation": shared_thread_view_wire(),
        }),
        json!({
            "kind": "sharedThreadInvitationRevoked",
            "requestId": REQ,
            "hostWorkspaceId": WS_A,
            "threadId": THREAD,
            "invitedWorkspaceId": WS_B,
        }),
        json!({
            "kind": "sharedThreadsListed",
            "limit": 20,
            "after": null,
            "invitations": [shared_thread_view_wire()],
            "nextAfter": {
                "threadId": THREAD,
                "hostWorkspaceId": WS_A,
                "invitedWorkspaceId": WS_B,
            },
        }),
    ];
    for answer in &answers {
        assert_round_trip_and_deny_unknown::<WorkspaceCollaborationAnswer>(answer.clone());
    }

    let refusals = [
        json!({"kind": "personCallerRequired"}),
        json!({"kind": "sameWorkspaceNotAllowed", "workspaceId": WS_A}),
        json!({"kind": "workspaceNotInPair", "workspaceId": WS_C}),
        json!({"kind": "proposerCannotSelfApprove", "proposingWorkspaceId": WS_A}),
        json!({"kind": "collaborationAlreadyProposed", "collaborationId": COLLAB}),
        json!({"kind": "collaborationAlreadyActive", "collaborationId": COLLAB}),
        json!({"kind": "collaborationAlreadyRevoked", "collaborationId": COLLAB}),
        json!({"kind": "collaborationNotFound", "collaborationId": COLLAB}),
        json!({
            "kind": "collaborationNotActive",
            "workspaceAId": WS_A,
            "workspaceBId": WS_B,
            "state": "proposed",
        }),
        json!({
            "kind": "collaborationNotActive",
            "workspaceAId": WS_A,
            "workspaceBId": WS_B,
            "state": null,
        }),
        json!({"kind": "workspaceAuthorityDenied", "workspaceId": WS_A}),
        json!({"kind": "workspaceNotFound", "workspaceId": WS_A}),
        json!({"kind": "threadNotInHostWorkspace", "hostWorkspaceId": WS_A, "threadId": THREAD}),
        json!({"kind": "sharedThreadAlreadyInvited", "threadId": THREAD, "invitedWorkspaceId": WS_B}),
        json!({"kind": "sharedThreadInvitationNotFound", "threadId": THREAD, "invitedWorkspaceId": WS_B}),
        json!({"kind": "requestIdReused"}),
    ];
    for refusal in &refusals {
        assert_round_trip_and_deny_unknown::<WorkspaceCollaborationRefusal>(refusal.clone());
    }

    let results = [
        json!({"kind": "done", "answer": answers[0]}),
        json!({"kind": "refused", "refusal": refusals[0]}),
        json!({"kind": "conflict"}),
        json!({"kind": "centralUnavailable"}),
        json!({"kind": "outcomeUnknown"}),
    ];
    for result in results {
        assert_round_trip_and_deny_unknown::<WorkspaceCollaborationResult>(result);
    }
}

#[test]
fn json_schemas_close_objects_and_expose_expected_variants() {
    let command_schema =
        serde_json::to_value(schemars::schema_for!(WorkspaceCollaborationCommand)).unwrap();
    assert_eq!(command_schema["additionalProperties"], json!(false));

    let op_schema =
        serde_json::to_value(schemars::schema_for!(WorkspaceCollaborationOperation)).unwrap();
    let op_variants = op_schema["oneOf"].as_array().unwrap();
    assert_eq!(op_variants.len(), 7);
    for variant in op_variants {
        assert_eq!(variant["additionalProperties"], json!(false));
    }

    let answer_schema =
        serde_json::to_value(schemars::schema_for!(WorkspaceCollaborationAnswer)).unwrap();
    let answer_variants = answer_schema["oneOf"].as_array().unwrap();
    assert_eq!(answer_variants.len(), 7);
    for variant in answer_variants {
        assert_eq!(variant["additionalProperties"], json!(false));
    }

    let refusal_schema =
        serde_json::to_value(schemars::schema_for!(WorkspaceCollaborationRefusal)).unwrap();
    let refusal_variants = refusal_schema["oneOf"].as_array().unwrap();
    assert_eq!(refusal_variants.len(), 15);
    for variant in refusal_variants {
        assert_eq!(variant["additionalProperties"], json!(false));
    }

    let result_schema =
        serde_json::to_value(schemars::schema_for!(WorkspaceCollaborationResult)).unwrap();
    let result_variants = result_schema["oneOf"].as_array().unwrap();
    assert_eq!(result_variants.len(), 5);
    for variant in result_variants {
        assert_eq!(variant["additionalProperties"], json!(false));
    }

    let view_schema =
        serde_json::to_value(schemars::schema_for!(WorkspaceCollaborationView)).unwrap();
    let view_branches = view_schema["oneOf"].as_array().unwrap();
    assert_eq!(view_branches.len(), 4);
    for branch in view_branches {
        assert_eq!(branch["additionalProperties"], json!(false));
        assert!(branch["properties"]["workspaceAId"].is_object());
        assert!(branch["properties"]["workspaceBId"].is_object());
    }

    let invite_schema =
        serde_json::to_value(schemars::schema_for!(SharedThreadInvitationView)).unwrap();
    assert_eq!(invite_schema["additionalProperties"], json!(false));

    let pair_schema = serde_json::to_value(schemars::schema_for!(CanonicalWorkspacePair)).unwrap();
    assert_eq!(pair_schema["additionalProperties"], json!(false));

    let limit_schema = serde_json::to_value(schemars::schema_for!(CollaborationPageLimit)).unwrap();
    assert_eq!(limit_schema["minimum"], json!(1));
    assert_eq!(limit_schema["maximum"], json!(100));
    assert_eq!(limit_schema["default"], json!(50));
}
