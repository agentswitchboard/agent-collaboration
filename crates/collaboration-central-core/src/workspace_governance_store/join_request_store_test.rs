use super::{JoinRequestRow, decode_row};
use central_storage::{ReadOutcome, SafeInteger, SqlValue};
use workspace_model::workspace_membership::{JoinRequestResolution, JoinRequestState};
use workspace_rules::workspace_join_request_machine::JoinRequestStatus;

const REQUEST: &str = "019f0000-0000-7000-8000-00000000c001";
const WORKSPACE: &str = "019f0000-0000-7000-8000-00000000c002";
const REQUESTER: &str = "019f0000-0000-7000-8000-00000000c003";
const MANAGER: &str = "019f0000-0000-7000-8000-00000000c004";
const CREATED: &str = "2026-12-06T10:00:00.000Z";
const EXPIRES: &str = "2026-12-20T10:00:00.000Z";

fn text(value: &str) -> SqlValue {
    SqlValue::Text(value.to_owned())
}

fn integer(value: i64) -> SqlValue {
    SqlValue::Integer(SafeInteger::new(value).unwrap())
}

fn decode(overrides: &[(&str, SqlValue)]) -> Result<JoinRequestRow, central_storage::StoreFailure> {
    let mut columns = vec![
        ("approval_id", text(REQUEST)),
        ("kind", text("workspace_join")),
        ("workspace_id", text(WORKSPACE)),
        ("requester_person_id", text(REQUESTER)),
        ("requester_org_revision", integer(3)),
        ("requester_person_revision", integer(7)),
        ("state", text("pending")),
        ("resolution_reason", SqlValue::Null),
        ("decided_by_person_id", SqlValue::Null),
        ("decided_at", SqlValue::Null),
        ("expires_at", text(EXPIRES)),
        (
            "detail_json",
            text(r#"{"requestedRole":"workspaceOperator","note":"release duty"}"#),
        ),
        ("created_at", text(CREATED)),
        ("updated_at", text(CREATED)),
    ];
    for (name, value) in overrides {
        columns
            .iter_mut()
            .find(|(column, _)| column == name)
            .unwrap()
            .1 = value.clone();
    }
    let rows = ReadOutcome {
        columns: columns.iter().map(|(name, _)| (*name).to_owned()).collect(),
        rows: vec![columns.into_iter().map(|(_, value)| value).collect()],
    };
    decode_row(&rows, &rows.rows[0])
}

#[test]
fn pending_and_decided_rows_decode_with_their_projections() {
    let pending = decode(&[]).unwrap();
    assert_eq!(pending.status, JoinRequestStatus::Pending);
    assert_eq!(
        pending.note.as_ref().map(|note| note.as_str()),
        Some("release duty")
    );
    let mine = serde_json::to_value(pending.mine()).unwrap();
    assert!(mine.get("decidedByPersonId").is_none(), "{mine}");
    let declined = decode(&[
        ("state", text("declined")),
        ("resolution_reason", text("requester_standing_changed")),
        ("decided_by_person_id", text(MANAGER)),
        ("decided_at", text(CREATED)),
    ])
    .unwrap();
    assert_eq!(
        declined.status,
        JoinRequestStatus::Ended {
            state: JoinRequestState::Declined,
            resolution: JoinRequestResolution::RequesterStandingChanged
        }
    );
    assert_eq!(
        declined
            .managed()
            .decided_by_person_id
            .map(String::from)
            .as_deref(),
        Some(MANAGER)
    );
}

/// DA-V6: kind, state, reason and decision metadata are checked together, and
/// the typed detail refuses anything it does not name.
#[test]
fn damaged_rows_fail_as_corrupt() {
    for overrides in [
        vec![("kind", text("session_join"))],
        // A known session kind is still not a join request.
        vec![("kind", text("session_admission"))],
        vec![("kind", text("session_full_access"))],
        vec![("state", text("cancelled"))],
        vec![("resolution_reason", text("expired"))],
        vec![("state", text("expired"))],
        vec![
            ("state", text("approved")),
            ("resolution_reason", text("manager_approved")),
            ("decided_at", text(CREATED)),
        ],
        vec![
            ("state", text("withdrawn")),
            ("resolution_reason", text("requester_withdrew")),
            ("decided_by_person_id", text(MANAGER)),
            ("decided_at", text(CREATED)),
        ],
        vec![("requester_org_revision", integer(0))],
        vec![("requester_person_revision", SqlValue::Null)],
        vec![(
            "detail_json",
            text(r#"{"requestedRole":"workspaceOperator"}"#),
        )],
        vec![(
            "detail_json",
            text(r#"{"requestedRole":"workspaceOperator","note":null,"count":2}"#),
        )],
        vec![(
            "detail_json",
            text(r#"{"requestedRole":"workspace_operator","note":null}"#),
        )],
        vec![(
            "detail_json",
            text(r#"{"requestedRole":"workspaceOperator","note":""}"#),
        )],
        vec![("expires_at", text("soon"))],
    ] {
        assert!(decode(&overrides).is_err(), "{overrides:?}");
    }
}

/// A request is due at exactly `expires_at`, never a millisecond before.
#[test]
fn a_pending_request_is_due_from_its_expiry_instant() {
    let pending = decode(&[]).unwrap();
    let expires: workspace_model::Timestamp = EXPIRES.parse().unwrap();
    assert!(!pending.is_due(expires - chrono::Duration::milliseconds(1)));
    assert!(pending.is_due(expires));
    let withdrawn = decode(&[
        ("state", text("withdrawn")),
        ("resolution_reason", text("requester_withdrew")),
        ("decided_at", text(CREATED)),
    ])
    .unwrap();
    assert!(!withdrawn.is_due(expires + chrono::Duration::days(1)));
}
