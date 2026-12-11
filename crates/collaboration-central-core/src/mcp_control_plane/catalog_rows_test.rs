use super::{AccountRow, decode_account};
use crate::mcp_control_plane::sql_columns::StoredRow;
use central_storage::{ReadOutcome, SafeInteger, SqlValue, StoreFailure};
use workspace_rules::mcp_account_access_machine::McpAccountAccessStatus;

const ACCOUNT: &str = "019f0000-0000-7000-8000-0000000acc01";
const CONNECTOR: &str = "019f0000-0000-7000-8000-00000000c0c0";
const OWNER: &str = "019f0000-0000-7000-8000-0000000a11ce";
const CEREMONY: &str = "019f0000-0000-7000-8000-00000000c001";
const AT: &str = "2026-12-10T10:00:00.000Z";

fn text(value: &str) -> SqlValue {
    SqlValue::Text(value.to_owned())
}

fn integer(value: i64) -> SqlValue {
    SqlValue::Integer(SafeInteger::new(value).unwrap())
}

fn decode(overrides: &[(&str, SqlValue)]) -> Result<AccountRow, StoreFailure> {
    let mut columns = vec![
        ("account_id", text(ACCOUNT)),
        ("connector_id", text(CONNECTOR)),
        ("ownership_kind", text("personal_owner_only")),
        ("owner_person_id", text(OWNER)),
        ("provider_subject", text("sub")),
        ("granted_scopes_json", text(r#"["issues:write"]"#)),
        ("pinned_hosts_json", text(r#"["api.linear.app"]"#)),
        ("access_state", text("connected")),
        ("credential_state", text("active")),
        ("account_generation", integer(3)),
        ("pending_ceremony_id", SqlValue::Null),
        ("last_activated_ceremony_id", text(CEREMONY)),
        ("created_at", text(AT)),
        ("updated_at", text(AT)),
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
    decode_account(&StoredRow::new(
        &rows,
        &rows.rows[0],
        "mcp_connected_accounts",
    ))
}

#[test]
fn a_sound_account_decodes_with_its_access_status_and_owner() {
    let account = decode(&[]).unwrap();
    assert_eq!(account.owner().map(|owner| owner.as_str()), Some(OWNER));
    assert!(matches!(
        account.access,
        McpAccountAccessStatus::Connected { generation: 3, .. }
    ));
    let replacing = decode(&[
        ("access_state", text("replacing")),
        ("pending_ceremony_id", text(CEREMONY)),
    ])
    .unwrap();
    assert!(matches!(
        replacing.access,
        McpAccountAccessStatus::Replacing { .. }
    ));
}

/// Closed unions are rebuilt from their columns; any disagreement, unknown
/// code or the commission's non-spec spellings fail as corrupt.
#[test]
fn damaged_accounts_fail_as_corrupt() {
    for overrides in [
        vec![("ownership_kind", text("org_shared"))],
        vec![("owner_person_id", SqlValue::Null)],
        vec![("ownership_kind", text("no_auth"))],
        vec![("access_state", text("pending_connect"))],
        vec![("access_state", text("replacing"))],
        vec![
            ("access_state", text("disconnected")),
            ("pending_ceremony_id", text(CEREMONY)),
        ],
        vec![("credential_state", text("healthy"))],
        vec![("credential_state", text("purged"))],
        vec![(
            "account_generation",
            SqlValue::Integer(SafeInteger::new(-1).unwrap()),
        )],
        vec![("pinned_hosts_json", text(r#"["HOST:443"]"#))],
        vec![("granted_scopes_json", text(r#"["two words"]"#))],
    ] {
        assert!(
            matches!(decode(&overrides), Err(StoreFailure::Corrupt { .. })),
            "{overrides:?}"
        );
    }
}
