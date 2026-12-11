//! The registration reader refuses a damaged approval or Sign-in floor row as
//! corrupt, under the same rules the governance reader and Sign-in apply to
//! those rows, instead of reading damage as a usable or inactive value.
use super::{AdmissionApprovalRow, PersonStandingRow, SignInRevisions};
use central_storage::StoreFailure;
use fleet_signin::person_proof::FloorRevision;

const AT: &str = "2030-03-17T17:46:40.000Z";
const OWNER: &str = "019f0000-0000-7000-8000-00000000a0f1";

fn approved_row() -> AdmissionApprovalRow {
    AdmissionApprovalRow {
        approval_id: "019f0000-0000-7000-8000-00000000a0f2".to_owned(),
        workspace_id: "019f0000-0000-7000-8000-00000000a0f3".to_owned(),
        requester_person_id: Some(OWNER.to_owned()),
        requester_org_revision: Some(3),
        requester_person_revision: Some(4),
        state: "approved".to_owned(),
        resolution_reason: Some("manager_approved".to_owned()),
        decided_by_person_id: Some(OWNER.to_owned()),
        decided_at: Some(AT.to_owned()),
        expires_at: AT.to_owned(),
        detail_json: r#"{"machineId":"019f0000-0000-7000-8000-00000000a0f4","enrollmentId":"019f0000-0000-7000-8000-00000000a0f5","agentSessionId":"chat-1","harness":"claude","consumedAt":null}"#.to_owned(),
        created_at: AT.to_owned(),
        updated_at: AT.to_owned(),
    }
}

fn revisions(organization: i64, person: i64) -> SignInRevisions {
    SignInRevisions {
        organization: FloorRevision::try_from(organization).unwrap(),
        person: FloorRevision::try_from(person).unwrap(),
    }
}

fn is_corrupt<Value: std::fmt::Debug>(decoded: Result<Value, StoreFailure>) -> bool {
    matches!(decoded, Err(StoreFailure::Corrupt { .. }))
}

#[test]
fn a_sound_approval_row_decodes_with_its_pinned_revisions() {
    let approval = approved_row().decode().unwrap();
    assert_eq!(approval.pinned_revisions, revisions(3, 4));
    assert_eq!(approval.decided_by.unwrap().as_str(), OWNER);
}

#[test]
fn an_approval_row_with_a_revision_out_of_range_is_corrupt() {
    for (organization, person) in [(0, 4), (3, 0), (-1, 4), (3, 1 << 53)] {
        let row = AdmissionApprovalRow {
            requester_org_revision: Some(organization),
            requester_person_revision: Some(person),
            ..approved_row()
        };
        assert!(is_corrupt(row.decode()), "{organization} {person}");
    }
}

/// Migration 0033 makes the requester columns nullable for Workspace Bot
/// `mcp_tool_call` rows; a session admission row without them is damage.
#[test]
fn an_approval_row_without_its_requester_or_pins_is_corrupt() {
    let rows = [
        AdmissionApprovalRow {
            requester_person_id: None,
            ..approved_row()
        },
        AdmissionApprovalRow {
            requester_org_revision: None,
            ..approved_row()
        },
        AdmissionApprovalRow {
            requester_person_revision: None,
            ..approved_row()
        },
    ];
    for row in rows {
        assert!(is_corrupt(row.decode()));
    }
}

#[test]
fn an_approval_row_whose_decision_time_is_not_a_timestamp_is_corrupt() {
    for decided_at in ["", "yesterday", "2030-13-40T99:99:99Z"] {
        let row = AdmissionApprovalRow {
            decided_at: Some(decided_at.to_owned()),
            ..approved_row()
        };
        assert!(is_corrupt(row.decode()), "{decided_at}");
    }
}

/// A session approval is never superseded: a stored `superseded` row is damage
/// even when every other field is exactly what a valid superseded join
/// request carries (its resolution, a decision time, and no deciding person,
/// since no manager decides it), so only the state check can refuse it.
#[test]
fn a_superseded_session_approval_row_is_corrupt() {
    for resolution in ["direct_enrollment", "workspace_archived"] {
        let row = AdmissionApprovalRow {
            state: "superseded".to_owned(),
            resolution_reason: Some(resolution.to_owned()),
            decided_by_person_id: None,
            decided_at: Some(AT.to_owned()),
            ..approved_row()
        };
        // The same fields pass the shared outcome rules for this state.
        let state = workspace_model::workspace_membership::JoinRequestState::Superseded;
        let reason =
            workspace_model::workspace_membership::JoinRequestResolution::from_stored(resolution)
                .unwrap();
        assert!(state.check_resolution(Some(reason)).is_ok());
        assert!(state.check_decision(false, true).is_ok());
        assert!(is_corrupt(row.decode()), "{resolution}");
    }
}

#[test]
fn an_approval_row_whose_created_or_updated_time_is_not_a_timestamp_is_corrupt() {
    for damaged in ["", "yesterday", "2030-13-40T99:99:99Z"] {
        let created = AdmissionApprovalRow {
            created_at: damaged.to_owned(),
            ..approved_row()
        };
        assert!(is_corrupt(created.decode()), "created_at {damaged:?}");
        let updated = AdmissionApprovalRow {
            updated_at: damaged.to_owned(),
            ..approved_row()
        };
        assert!(is_corrupt(updated.decode()), "updated_at {damaged:?}");
    }
}

fn floors(org_state: &str, org_revision: i64, person: Option<(&str, i64)>) -> PersonStandingRow {
    PersonStandingRow {
        org_state: org_state.to_owned(),
        org_revision,
        person_state: person.map(|(state, _)| state.to_owned()),
        person_revision: person.map(|(_, revision)| revision),
    }
}

#[test]
fn active_floors_read_as_their_revisions_and_inactive_ones_as_none() {
    assert_eq!(
        floors("active", 3, Some(("active", 4))).decode().unwrap(),
        Some(revisions(3, 4))
    );
    for row in [
        floors("stopped", 3, Some(("active", 4))),
        floors("deleted", 3, Some(("active", 4))),
        floors("active", 3, Some(("inactive", 4))),
        floors("active", 3, None),
    ] {
        assert_eq!(row.decode().unwrap(), None);
    }
}

#[test]
fn a_damaged_floor_is_corrupt_rather_than_inactive() {
    let damaged = [
        floors("Active", 3, Some(("active", 4))),
        floors("active", 3, Some(("enabled", 4))),
        floors("active", 0, Some(("active", 4))),
        floors("active", 3, Some(("active", -2))),
        PersonStandingRow {
            person_revision: None,
            ..floors("active", 3, Some(("active", 4)))
        },
        PersonStandingRow {
            person_state: None,
            ..floors("active", 3, Some(("active", 4)))
        },
    ];
    for row in damaged {
        assert!(is_corrupt(row.decode()));
    }
}
