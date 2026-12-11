use super::super::{
    DurableActionKind, GovernanceActorKind, GovernanceEventAction, GovernanceSubjectKind,
    JoinRequestResolution, JoinRequestState, MemberEventAction, MemberEventOrigin,
    MembershipAddedVia, MembershipState, WorkspaceRole,
};
use serde::{Serialize, de::DeserializeOwned};
use std::fmt::Debug;

/// One closed code's stored and wire spellings, as migration 0028 and the
/// Person wire contract name them.
fn assert_spellings<Code>(
    all: &[Code],
    as_stored: fn(Code) -> &'static str,
    from_stored: fn(&str) -> Result<Code, super::UnknownStoredCode>,
    expected: &[(&str, &str)],
) where
    Code: Copy + Debug + Eq + Serialize + DeserializeOwned,
{
    assert_eq!(all.len(), expected.len(), "{all:?}");
    for (code, (stored, wire)) in all.iter().copied().zip(expected) {
        assert_eq!(as_stored(code), *stored);
        assert_eq!(from_stored(stored), Ok(code));
        assert_eq!(serde_json::to_value(code).unwrap(), serde_json::json!(wire));
        assert_eq!(
            serde_json::from_value::<Code>(serde_json::json!(wire)).unwrap(),
            code
        );
        // The other spelling is never accepted in the wrong place.
        if stored != wire {
            assert!(from_stored(wire).is_err(), "{wire} is not stored text");
            assert!(serde_json::from_value::<Code>(serde_json::json!(stored)).is_err());
        }
        assert!(from_stored(&stored.to_uppercase()).is_err());
    }
}

#[test]
fn every_code_has_its_designed_stored_and_wire_spelling() {
    assert_spellings(
        WorkspaceRole::ALL,
        WorkspaceRole::as_stored,
        WorkspaceRole::from_stored,
        &[
            ("workspace_manager", "workspaceManager"),
            ("workspace_operator", "workspaceOperator"),
            ("workspace_member", "workspaceMember"),
        ],
    );
    assert_spellings(
        MembershipState::ALL,
        MembershipState::as_stored,
        MembershipState::from_stored,
        &[("active", "active"), ("removed", "removed")],
    );
    assert_spellings(
        MembershipAddedVia::ALL,
        MembershipAddedVia::as_stored,
        MembershipAddedVia::from_stored,
        &[
            ("creator", "creator"),
            ("invite", "invite"),
            ("join_request_approved", "joinRequestApproved"),
            ("owner_self_join", "ownerSelfJoin"),
        ],
    );
    assert_spellings(
        MemberEventAction::ALL,
        MemberEventAction::as_stored,
        MemberEventAction::from_stored,
        &[
            ("created", "created"),
            ("added", "added"),
            ("role_updated", "roleUpdated"),
            ("removed", "removed"),
            ("left", "left"),
            ("owner_self_joined", "ownerSelfJoined"),
        ],
    );
    assert_spellings(
        MemberEventOrigin::ALL,
        MemberEventOrigin::as_stored,
        MemberEventOrigin::from_stored,
        &[
            ("creator", "creator"),
            ("invite", "invite"),
            ("join_request_approved", "joinRequestApproved"),
            ("owner_self_join", "ownerSelfJoin"),
            ("self_leave", "selfLeave"),
            ("manager_action", "managerAction"),
        ],
    );
    assert_spellings(
        DurableActionKind::ALL,
        DurableActionKind::as_stored,
        DurableActionKind::from_stored,
        &[
            ("workspace_join", "workspaceJoin"),
            ("session_admission", "sessionAdmission"),
            ("session_full_access", "sessionFullAccess"),
            ("mcp_tool_call", "mcpToolCall"),
        ],
    );
    assert_spellings(
        GovernanceActorKind::ALL,
        GovernanceActorKind::as_stored,
        GovernanceActorKind::from_stored,
        &[("person", "person"), ("system_clock", "systemClock")],
    );
    assert_spellings(
        GovernanceSubjectKind::ALL,
        GovernanceSubjectKind::as_stored,
        GovernanceSubjectKind::from_stored,
        &[
            ("join_request", "joinRequest"),
            ("org_workspace_settings", "orgWorkspaceSettings"),
            ("session_approval", "sessionApproval"),
        ],
    );
    assert_spellings(
        GovernanceEventAction::ALL,
        GovernanceEventAction::as_stored,
        GovernanceEventAction::from_stored,
        &[
            ("join_requested", "joinRequested"),
            ("join_approved", "joinApproved"),
            ("join_declined", "joinDeclined"),
            ("join_withdrawn", "joinWithdrawn"),
            ("join_expired", "joinExpired"),
            ("join_superseded", "joinSuperseded"),
            ("org_settings_updated", "orgSettingsUpdated"),
            ("session_approval_requested", "sessionApprovalRequested"),
            ("session_approval_approved", "sessionApprovalApproved"),
            ("session_approval_declined", "sessionApprovalDeclined"),
            ("session_approval_withdrawn", "sessionApprovalWithdrawn"),
            ("session_approval_expired", "sessionApprovalExpired"),
            ("session_approval_consumed", "sessionApprovalConsumed"),
        ],
    );
    assert_spellings(
        JoinRequestState::ALL,
        JoinRequestState::as_stored,
        JoinRequestState::from_stored,
        &[
            ("pending", "pending"),
            ("approved", "approved"),
            ("declined", "declined"),
            ("withdrawn", "withdrawn"),
            ("expired", "expired"),
            ("superseded", "superseded"),
        ],
    );
    assert_spellings(
        JoinRequestResolution::ALL,
        JoinRequestResolution::as_stored,
        JoinRequestResolution::from_stored,
        &[
            ("manager_approved", "managerApproved"),
            ("manager_declined", "managerDeclined"),
            ("requester_standing_changed", "requesterStandingChanged"),
            ("requester_withdrew", "requesterWithdrew"),
            ("expired", "expired"),
            ("direct_enrollment", "directEnrollment"),
            ("workspace_archived", "workspaceArchived"),
        ],
    );
}

/// Any stored text decodes exactly when it is one of the closed spellings, and
/// then to the value that writes it; a corrupt row names its column's code.
#[hegel::test(test_cases = 300)]
fn stored_role_text_decodes_only_to_the_value_that_wrote_it(case: hegel::TestCase) {
    use hegel::generators as gs;
    let known: Vec<&str> = WorkspaceRole::ALL
        .iter()
        .map(|role| role.as_stored())
        .collect();
    let stored: String = if case.draw(gs::booleans()) {
        case.draw(gs::sampled_from(known.clone())).to_owned()
    } else {
        case.draw(gs::text().max_size(24))
    };
    match WorkspaceRole::from_stored(&stored) {
        Ok(role) => assert_eq!(role.as_stored(), stored),
        Err(corrupt) => {
            assert!(!known.contains(&stored.as_str()), "{stored:?}");
            assert_eq!(corrupt.code, "WorkspaceRole");
            assert_eq!(corrupt.value, stored);
        }
    }
}
