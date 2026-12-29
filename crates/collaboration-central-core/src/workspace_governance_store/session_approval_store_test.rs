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
        ("workspace_name", text("alpha")),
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
    assert_eq!(pending.record().workspace_name.as_str(), "alpha");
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
        vec![("workspace_name", SqlValue::Null)],
        vec![("workspace_name", SqlValue::Blob(vec![]))],
        vec![("workspace_name", text(" alpha "))],
        vec![("workspace_name", text(""))],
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

async fn approval_store() -> crate::mcp_control_plane::SqliteCentral {
    seeded_approval_store(false).await
}
async fn seeded_approval_store(damage: bool) -> crate::mcp_control_plane::SqliteCentral {
    use central_engine_test_support::sqlite::{database, key};
    let mut db = database(&fleet_storage_schema::workspace_migrations::central_migrator()).await;
    for (index, name) in [(0, "alpha"), (1, "beta")] {
        sqlx::query("INSERT INTO directory_workspaces (workspace_id,name,state,created_at,updated_at) VALUES (?,?,'active',?,?)")
            .bind(key(20+index)).bind(name).bind(CREATED).bind(CREATED).execute(&mut db).await.unwrap();
        for offset in 0..4 {
            sqlx::query("INSERT INTO durable_action_approvals
                (approval_id,kind,workspace_id,requester_person_id,requester_org_revision,requester_person_revision,state,expires_at,detail_json,created_at,updated_at)
                VALUES (?,'session_admission',?,?,3,7,'pending',?,?,?,?)")
                .bind(key(100+index*4+offset)).bind(key(20+index)).bind(key(30+offset))
                .bind(EXPIRES).bind(admission_detail("null")).bind(CREATED).bind(CREATED)
                .execute(&mut db).await.unwrap();
        }
    }
    if damage {
        sqlx::query("UPDATE durable_action_approvals SET detail_json='{}' WHERE approval_id=?")
            .bind(key(100))
            .execute(&mut db)
            .await
            .unwrap();
    }
    crate::mcp_control_plane::SqliteCentral::from_connection(db)
}

#[tokio::test]
async fn every_reader_joins_the_directory_name_for_its_own_workspace() {
    use super::{
        DurableActionKind, read_open_for, read_owner_page, read_owner_pending,
        read_session_approval,
    };
    use central_engine_test_support::sqlite::key;
    let host = approval_store().await;
    let owner = key(30).parse().unwrap();
    let mut expected = Vec::new();
    for (index, name) in [(0, "alpha"), (1, "beta")] {
        let id = key(100 + index * 4).parse().unwrap();
        let workspace = key(20 + index).parse().unwrap();
        let row = read_session_approval(&host, &id).await.unwrap().unwrap();
        assert_eq!(row.record().workspace_name.as_str(), name);
        assert_eq!(row.workspace_id, workspace);
        let open = read_open_for(
            &host,
            &owner,
            &workspace,
            DurableActionKind::SessionAdmission,
        )
        .await
        .unwrap();
        assert_eq!(open, std::slice::from_ref(&row));
        expected.push(row);
    }
    assert_eq!(
        read_owner_pending(&mut Default::default(), &host, &owner)
            .await
            .unwrap(),
        expected
    );
    assert_eq!(
        read_owner_page(&mut Default::default(), &host, &owner, None, None, None, 10)
            .await
            .unwrap(),
        expected
    );
}

#[test]
fn a_session_point_read_only_reveals_the_requested_owners_record() {
    use central_engine_test_support::{reach::ReachTracker, sqlite::key};
    use hegel::generators as gs;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let host = runtime.block_on(approval_store());
    let mut reach = ReachTracker::new(&["alpha", "beta", "foreign", "missing"]);
    hegel::Hegel::new(|case: hegel::TestCase| {
        let workspace = case.draw(gs::integers::<u32>().max_value(1));
        let owner = case.draw(gs::integers::<u32>().max_value(3));
        let caller = case.draw(gs::integers::<u32>().max_value(3));
        let missing = case.draw(gs::booleans());
        let id = key(if missing {
            108
        } else {
            100 + workspace * 4 + owner
        })
        .parse()
        .unwrap();
        let person = key(30 + caller).parse().unwrap();
        let row = runtime
            .block_on(super::read_for_owner(&host, &id, &person))
            .unwrap();
        if missing || owner != caller {
            assert!(row.is_none());
            reach.mark(if missing { "missing" } else { "foreign" });
        } else {
            let row = row.unwrap();
            assert_eq!(row.owner, person);
            assert_eq!(row.id, id);
            assert_eq!(row.workspace_id.as_str(), key(20 + workspace));
            let name = if workspace == 0 { "alpha" } else { "beta" };
            assert_eq!(row.workspace_name.as_str(), name);
            reach.mark(name);
        }
    })
    .settings(hegel::Settings::new().test_cases(300).seed(Some(167)))
    .run();
    eprintln!("point read {reach:?}");
    reach.assert_all_reached();
}

#[test]
fn late_grants_preserve_the_full_ten_minutes_for_both_session_operations() {
    for full in [false, true] {
        let mut fields = approved();
        if full {
            fields.extend([
                ("kind", text("session_full_access")),
                ("detail_json", text(&full_access_detail(""))),
            ]);
        }
        let mut row = decode(&fields).unwrap();
        let minute = chrono::Duration::minutes(1);
        row.decided_at = Some(row.expires_at - minute * 2);
        assert!(row.grant_is_usable_at(row.expires_at + minute * 5));
        assert!(!row.grant_is_usable_at(row.expires_at + minute * 8));
        row.status = SessionApprovalStatus::Approved { consumed: true };
        assert!(!row.grant_is_usable_at(row.expires_at + minute * 5));
    }
}

#[tokio::test]
async fn damaged_owner_approval_is_skipped_only_on_display() {
    use central_engine_test_support::sqlite::key;
    let host = seeded_approval_store(true).await;
    let owner = key(30).parse().unwrap();
    let mut skipped = fleet_runtime_ports::SkippedStoredRows::default();
    let page = super::read_owner_page(&mut skipped, &host, &owner, None, None, None, 10)
        .await
        .unwrap();
    assert_eq!(skipped.count(), 1);
    assert_eq!(page.len(), 1);
    assert_eq!(page[0].workspace_name.as_str(), "beta");
    assert!(matches!(
        super::read_session_approval(&host, &key(100).parse().unwrap()).await,
        Err(central_storage::StoreFailure::Corrupt { .. })
    ));
}
