//! Expected migration 0028 shape (workspace-collaboration/DEL-04): the
//! membership, durable action approval and governance tables, their indexes
//! and foreign keys, and the three columns added to existing tables. Each host
//! reads these catalog queries from its own freshly migrated store.

use central_storage::SqlValue::{self, Text};

/// Column names, in declaration order, of every table 0028 creates, as the current schema holds
/// them.
pub const MEMBERSHIP_TABLE_COLUMNS: &str = "
SELECT tables.name, group_concat(columns.name ORDER BY columns.cid)
FROM sqlite_schema tables, pragma_table_info(tables.name) columns
WHERE tables.type = 'table'
  AND tables.name IN ('durable_action_approvals', 'workspace_governance_events',
                      'workspace_member_events', 'workspace_members')
GROUP BY tables.name
ORDER BY tables.name";

pub fn membership_table_columns() -> Vec<Vec<SqlValue>> {
    [
        (
            "durable_action_approvals",
            "approval_id,kind,workspace_id,requester_person_id,requester_org_revision,requester_person_revision,state,resolution_reason,decided_by_person_id,decided_at,expires_at,detail_json,created_at,updated_at",
        ),
        (
            "workspace_governance_events",
            "event_id,workspace_id,actor_kind,actor_person_id,subject_kind,join_request_id,requester_person_id,action,detail_json,created_at,updated_at",
        ),
        (
            "workspace_member_events",
            "event_id,workspace_id,target_person_id,actor_person_id,action,prior_role,new_role,origin,created_at,updated_at",
        ),
        (
            "workspace_members",
            // 0032 appends `workspace_auth_epoch`, the ticket fence (`sessions/DEL-23`).
            "membership_id,workspace_id,person_id,role,state,membership_generation,added_via,added_by_person_id,removed_at,removed_by_person_id,created_at,updated_at,workspace_auth_epoch",
        ),
    ]
    .into_iter()
    .map(|(table, columns)| vec![Text(table.into()), Text(columns.into())])
    .collect()
}

/// Every named (non-automatic) index on the 0028 tables, in column order,
/// with its partial flag.
pub const MEMBERSHIP_INDEXES: &str = r#"
SELECT tables.name, indexes.name, CAST(indexes."unique" AS TEXT), CAST(indexes.partial AS TEXT),
       (SELECT group_concat(name) FROM
           (SELECT name FROM pragma_index_info(indexes.name) ORDER BY seqno))
FROM sqlite_schema tables, pragma_index_list(tables.name) indexes
WHERE tables.type = 'table'
  AND tables.name IN ('durable_action_approvals', 'workspace_governance_events',
                      'workspace_member_events', 'workspace_members')
  AND indexes.origin = 'c'
ORDER BY tables.name, indexes.name"#;

pub fn membership_indexes() -> Vec<Vec<SqlValue>> {
    [
        (
            "durable_action_approvals",
            "durable_action_approvals_by_requester",
            false,
            false,
            "requester_person_id,kind,workspace_id,approval_id",
        ),
        (
            "durable_action_approvals",
            "durable_action_approvals_by_workspace",
            false,
            false,
            "workspace_id,kind,state,approval_id",
        ),
        (
            "durable_action_approvals",
            "durable_action_approvals_one_pending_workspace_join",
            true,
            true,
            "workspace_id,requester_person_id",
        ),
        (
            "workspace_governance_events",
            "workspace_governance_events_by_workspace",
            false,
            false,
            "workspace_id,event_id",
        ),
        (
            "workspace_member_events",
            "workspace_member_events_by_workspace",
            false,
            false,
            "workspace_id,event_id",
        ),
        (
            "workspace_members",
            "workspace_members_by_person",
            false,
            false,
            "person_id,workspace_id",
        ),
        (
            "workspace_members",
            "workspace_members_by_workspace",
            false,
            false,
            "workspace_id,membership_id",
        ),
        (
            "workspace_members",
            "workspace_members_pair",
            true,
            false,
            "workspace_id,person_id",
        ),
    ]
    .into_iter()
    .map(|(table, index, unique, partial, columns)| {
        vec![
            Text(table.into()),
            Text(index.into()),
            Text(u8::from(unique).to_string()),
            Text(u8::from(partial).to_string()),
            Text(columns.into()),
        ]
    })
    .collect()
}

/// Foreign keys of the 0028 tables: each names its directory workspace.
pub const MEMBERSHIP_FOREIGN_KEYS: &str = r#"
SELECT tables.name, fk."from", fk."table", fk."to"
FROM sqlite_schema tables, pragma_foreign_key_list(tables.name) fk
WHERE tables.type = 'table'
  AND tables.name IN ('durable_action_approvals', 'workspace_governance_events',
                      'workspace_member_events', 'workspace_members')
ORDER BY tables.name, fk."from""#;

pub fn membership_foreign_keys() -> Vec<Vec<SqlValue>> {
    [
        "durable_action_approvals",
        "workspace_governance_events",
        "workspace_member_events",
        "workspace_members",
    ]
    .into_iter()
    .map(|table| {
        vec![
            Text(table.into()),
            Text("workspace_id".into()),
            Text("directory_workspaces".into()),
            Text("workspace_id".into()),
        ]
    })
    .collect()
}

/// The columns 0028 adds to existing tables: (table, column, declared type,
/// NOT NULL flag, default or empty).
pub const MEMBERSHIP_ADDED_COLUMNS: &str = r#"
SELECT tables.name, columns.name, columns.type, CAST(columns."notnull" AS TEXT),
       coalesce(columns.dflt_value, '')
FROM sqlite_schema tables, pragma_table_info(tables.name) columns
WHERE tables.type = 'table'
  AND ((tables.name = 'actor_machine_sessions' AND columns.name = 'created_by_person_id')
    OR (tables.name = 'login_machine_allowances' AND columns.name = 'allowance_generation')
    OR (tables.name = 'actor_session_reattachment_authorizations'
        AND columns.name = 'authorized_membership_generation'))
ORDER BY tables.name"#;

pub fn membership_added_columns() -> Vec<Vec<SqlValue>> {
    [
        (
            "actor_machine_sessions",
            "created_by_person_id",
            "TEXT",
            "0",
            "",
        ),
        (
            "actor_session_reattachment_authorizations",
            "authorized_membership_generation",
            "INTEGER",
            "0",
            "",
        ),
        (
            "login_machine_allowances",
            "allowance_generation",
            "INTEGER",
            "1",
            "1",
        ),
    ]
    .into_iter()
    .map(|(table, column, declared, not_null, default)| {
        vec![
            Text(table.into()),
            Text(column.into()),
            Text(declared.into()),
            Text(not_null.into()),
            Text(default.into()),
        ]
    })
    .collect()
}

/// The predicate of the one-pending-join index, as the engine stored it.
pub const PENDING_JOIN_INDEX_SQL: &str = "SELECT sql FROM sqlite_schema WHERE type = 'index' AND name = 'durable_action_approvals_one_pending_workspace_join'";

pub fn pending_join_index_sql() -> Vec<Vec<SqlValue>> {
    vec![vec![Text(
        "CREATE UNIQUE INDEX durable_action_approvals_one_pending_workspace_join\n    ON durable_action_approvals (workspace_id, requester_person_id)\n    WHERE kind = 'workspace_join' AND state = 'pending'".into(),
    )]]
}

/// The catalog reads and their expected rows, for a host test to walk.
pub fn membership_schema_expectations() -> [(&'static str, Vec<Vec<SqlValue>>); 5] {
    [
        (MEMBERSHIP_TABLE_COLUMNS, membership_table_columns()),
        (MEMBERSHIP_INDEXES, membership_indexes()),
        (MEMBERSHIP_FOREIGN_KEYS, membership_foreign_keys()),
        (MEMBERSHIP_ADDED_COLUMNS, membership_added_columns()),
        (PENDING_JOIN_INDEX_SQL, pending_join_index_sql()),
    ]
}
