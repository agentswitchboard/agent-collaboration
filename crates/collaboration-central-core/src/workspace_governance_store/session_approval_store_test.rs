use super::{SessionApprovalRow, decode_row};
use central_link_protocol::person_link_rpc::{SessionApprovalKind, SessionApprovalSubject};
use central_storage::{ReadOutcome, SafeInteger, SqlValue};
use workspace_model::workspace_membership::JoinRequestState;
use workspace_rules::session_approval_machine::SessionApprovalStatus;

const APPROVAL: &str = "019f0000-0000-7000-8000-00000000d001";
const WORKSPACE: &str = "019f0000-0000-7000-8000-00000000d002";
const OWNER: &str = "019f0000-0000-7000-8000-00000000d003";
const MACHINE: &str = "019f0000-0000-7000-8000-00000000d004";
const ENROLLMENT: &str = "019f0000-0000-7000-8000-00000000d005";
const CREATED: &str = "2026-12-07T10:00:00.000Z";
const EXPIRES: &str = "2026-12-07T10:15:00.000Z";

fn text(value: &str) -> SqlValue {
    SqlValue::Text(value.to_owned())
}

fn admission_detail(consumed_at: &str) -> String {
    format!(
        r#"{{"machineId":"{MACHINE}","enrollmentId":"{ENROLLMENT}","agentSessionId":"chat-1","harness":"claude","consumedAt":{consumed_at}}}"#
    )
}

fn full_access_detail(extra: &str) -> String {
    format!(
        r#"{{"machineId":"{MACHINE}","enrollmentId":"{ENROLLMENT}","target":{{"kind":"createSession","endpointId":"claude-local","operationId":"op-1","mode":"bypassPermissions"}},"requestedBySessionId":null,"note":null,"consumedAt":null{extra}}}"#
    )
}

fn decode(
    overrides: &[(&str, SqlValue)],
) -> Result<SessionApprovalRow, central_storage::StoreFailure> {
    let integer = |value| {
        SafeInteger::new(value)
            .map(SqlValue::Integer)
            .map_err(|_| central_storage::StoreFailure::Unavailable)
    };
    let mut columns = vec![
        ("approval_id", text(APPROVAL)),
        ("kind", text("session_admission")),
        ("workspace_id", text(WORKSPACE)),
        ("requester_person_id", text(OWNER)),
        ("requester_org_revision", integer(3)?),
        ("requester_person_revision", integer(7)?),
        ("state", text("pending")),
        ("resolution_reason", SqlValue::Null),
        ("decided_by_person_id", SqlValue::Null),
        ("decided_at", SqlValue::Null),
        ("expires_at", text(EXPIRES)),
        ("detail_json", text(&admission_detail("null"))),
        ("created_at", text(CREATED)),
        ("updated_at", text(CREATED)),
    ];
    for (name, value) in overrides {
        columns
            .iter_mut()
            .find(|(column, _)| column == name)
            .ok_or(central_storage::StoreFailure::Unavailable)?
            .1 = value.clone();
    }
    let rows = ReadOutcome {
        columns: columns.iter().map(|(name, _)| (*name).to_owned()).collect(),
        rows: vec![columns.into_iter().map(|(_, value)| value).collect()],
    };
    decode_row(&rows, &rows.rows[0])
}

fn approved() -> Vec<(&'static str, SqlValue)> {
    vec![
        ("state", text("approved")),
        ("resolution_reason", text("manager_approved")),
        ("decided_by_person_id", text(OWNER)),
        ("decided_at", text(CREATED)),
    ]
}

#[test]
fn both_kinds_decode_with_their_subject_and_status() {
    let pending = decode(&[]).unwrap();
    assert_eq!(pending.status, SessionApprovalStatus::Pending);
    assert_eq!(pending.kind(), SessionApprovalKind::SessionAdmission);
    assert!(matches!(
        pending.subject,
        SessionApprovalSubject::SessionAdmission { .. }
    ));
    assert_eq!(pending.machine_id.as_str(), MACHINE);
    assert_eq!(pending.record().state, JoinRequestState::Pending);

    let mut used = approved();
    used.push((
        "detail_json",
        text(&admission_detail(r#""2026-12-07T10:05:00Z""#)),
    ));
    let used = decode(&used).unwrap();
    assert_eq!(
        used.status,
        SessionApprovalStatus::Approved { consumed: true }
    );
    assert!(used.record().consumed_at.is_some());

    let full_access = decode(&[
        ("kind", text("session_full_access")),
        ("detail_json", text(&full_access_detail(""))),
    ])
    .unwrap();
    assert_eq!(full_access.kind(), SessionApprovalKind::SessionFullAccess);
}

/// Damaged rows, and rows of another kind, fail as corrupt: a session
/// approval reader never treats a join request as one.
#[test]
fn damaged_or_foreign_rows_fail_as_corrupt() {
    let mut declined_but_used = vec![
        ("state", text("declined")),
        ("resolution_reason", text("manager_declined")),
        ("decided_by_person_id", text(OWNER)),
        ("decided_at", text(CREATED)),
    ];
    declined_but_used.push((
        "detail_json",
        text(&admission_detail(r#""2026-12-07T10:05:00Z""#)),
    ));
    for overrides in [
        vec![("kind", text("workspace_join"))],
        vec![("kind", text("session_join"))],
        // 0033 lets an mcp_tool_call row carry no requester; a session
        // approval reader refuses both that kind and a NULL requester.
        vec![("kind", text("mcp_tool_call"))],
        vec![("requester_person_id", SqlValue::Null)],
        vec![("requester_org_revision", SqlValue::Null)],
        vec![("requester_person_revision", SqlValue::Null)],
        vec![("state", text("superseded"))],
        vec![("state", text("approved"))],
        vec![("detail_json", text(r#"{"machineId":"x"}"#))],
        vec![("detail_json", text(&full_access_detail("")))],
        vec![
            ("kind", text("session_full_access")),
            ("detail_json", text(&full_access_detail(r#","extra":1"#))),
        ],
        vec![
            ("kind", text("session_full_access")),
            ("detail_json", text(&admission_detail("null"))),
        ],
        declined_but_used,
        vec![("expires_at", text("soon"))],
    ] {
        assert!(decode(&overrides).is_err(), "{overrides:?}");
    }
}

#[test]
fn a_pending_approval_is_due_from_its_expiry_instant() {
    let row = decode(&[]).unwrap();
    let expires = row.expires_at;
    assert!(!row.is_due(expires - chrono::Duration::milliseconds(1)));
    assert!(row.is_due(expires));
    let approved = decode(&approved()).unwrap();
    assert!(!approved.is_due(expires));
}
