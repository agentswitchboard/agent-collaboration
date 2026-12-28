//! Expected application tables in a freshly migrated organization and workspace.

pub const APPLICATION_TABLE_NAMES: &str = "SELECT name FROM sqlite_schema WHERE type='table' AND substr(name,1,7)<>'sqlite_' AND name<>'_sqlx_migrations' ORDER BY name";

/// Compares every owning store ledger row with the approved migration source.
/// Reopen and rollback witnesses also compare the complete before and after values.
pub fn check_applied_migrations<'a>(
    history: &central_storage::ReadOutcome,
    expected: impl IntoIterator<Item = (i64, &'a str, &'a [u8])>,
) -> Result<(), String> {
    use central_storage::SqlValue;
    if history.columns
        != [
            "version",
            "description",
            "installed_on",
            "success",
            "checksum",
            "execution_time",
        ]
    {
        return Err(format!(
            "unexpected migration history columns: {:?}",
            history.columns
        ));
    }
    let expected: Vec<_> = expected.into_iter().collect();
    if history.rows.len() != expected.len() {
        return Err(format!(
            "expected {} migration history rows, found {}",
            expected.len(),
            history.rows.len()
        ));
    }
    for (row, (expected_version, expected_description, expected_checksum)) in
        history.rows.iter().zip(expected)
    {
        let [
            SqlValue::Integer(version),
            SqlValue::Text(description),
            SqlValue::Text(installed_on),
            SqlValue::Integer(success),
            checksum,
            SqlValue::Integer(execution_time),
        ] = row.as_slice()
        else {
            return Err(format!(
                "migration {expected_version} has unexpected ledger values: {row:?}"
            ));
        };
        let checksum_matches = match checksum {
            SqlValue::Blob(checksum) => checksum == expected_checksum,
            SqlValue::Text(checksum) => {
                let expected_hex: String = expected_checksum
                    .iter()
                    .map(|byte| format!("{byte:02X}"))
                    .collect();
                checksum == &expected_hex
            }
            SqlValue::Null | SqlValue::Integer(_) => false,
        };
        if version.get() != expected_version
            || description != expected_description
            || chrono::NaiveDateTime::parse_from_str(installed_on, "%Y-%m-%d %H:%M:%S").is_err()
            || success.get() != 1
            || execution_time.get() < -1
            || !checksum_matches
        {
            return Err(format!(
                "migration {expected_version} ledger row did not match: {row:?}"
            ));
        }
    }
    Ok(())
}

/// Project canonical organization actors into the wire identity asserted by
/// the host fixtures. Every value comes from the owning subtype row.
#[macro_export]
macro_rules! canonical_actor_readback {
    ($query:literal) => {
        concat!(
            "WITH canonical_actors AS (
                SELECT a.actor_id AS actor_identity_id, 'agentSession' AS identity_kind,
                       json_object('kind','agentSession','session',json_object('machineId',s.current_machine_id,'sessionId',s.current_agent_session_id)) AS identity,
                       a.notice_cadence,a.created_at,a.updated_at
                  FROM actor_identities a JOIN actor_machine_sessions s ON s.central_session_id=a.actor_id
                 WHERE a.actor_kind='session'
                UNION ALL
                SELECT a.actor_id,'person',json_object('kind','person','personId',p.person_id),a.notice_cadence,a.created_at,a.updated_at
                  FROM actor_identities a JOIN actor_persons p ON p.actor_id=a.actor_id
                 WHERE a.actor_kind='person'
            ) ",
            $query
        )
    };
}

/// The initial workspace and the canonical actor of an already enrolled
/// fixture session. Real link admission tests register their own sessions.
#[cfg(feature = "session-link-test-support")]
pub fn seed_workspace_session(
    workspace: &workspace_ids::WorkspaceId,
    actor: &workspace_ids::CentralSessionId,
    address: &workspace_ids::SessionRef,
    enrollment: &fleet_identity_protocol::EnrollmentId,
    now: workspace_model::Timestamp,
) -> central_storage::StatementBatch {
    use central_storage::{
        AlarmUpdate, GuardedStatement, RowExpectation, SqlValue, Statement, StatementBatch,
    };
    let text = |value: &str| SqlValue::Text(value.to_owned());
    let at = now.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let add = |sql, args| GuardedStatement {
        statement: Statement { sql, args },
        expect: RowExpectation::Exactly(1),
    };
    StatementBatch {
        statements: vec![
            add(
                "INSERT INTO directory_workspaces(workspace_id,name,state,created_at,updated_at) VALUES (?,'Workspace','active',?,?)",
                vec![text(workspace.as_str()), text(&at), text(&at)],
            ),
            add(
                crate::REPLACE_FIXTURE_ALLOWANCES_SQL,
                vec![
                    text(&format!(r#"["{workspace}"]"#)),
                    text(address.machine_id.as_str()),
                ],
            ),
        ].into_iter().chain(registered_session_rows(actor, address, enrollment, workspace, now)).collect(),
        alarm: AlarmUpdate::Unchanged,
    }
}

#[cfg(feature = "session-link-test-support")]
pub fn registered_session_rows(
    actor: &workspace_ids::CentralSessionId,
    address: &workspace_ids::SessionRef,
    enrollment: &fleet_identity_protocol::EnrollmentId,
    workspace: &workspace_ids::WorkspaceId,
    now: workspace_model::Timestamp,
) -> [central_storage::GuardedStatement; 3] {
    registered_session_rows_with_hash(
        actor,
        address,
        enrollment,
        workspace,
        now,
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
    )
}

#[cfg(feature = "session-link-test-support")]
pub fn registered_session_rows_with_hash(
    actor: &workspace_ids::CentralSessionId,
    address: &workspace_ids::SessionRef,
    enrollment: &fleet_identity_protocol::EnrollmentId,
    workspace: &workspace_ids::WorkspaceId,
    now: workspace_model::Timestamp,
    hash: &str,
) -> [central_storage::GuardedStatement; 3] {
    use central_storage::{GuardedStatement, RowExpectation, SqlValue, Statement};
    let text = |value: &str| SqlValue::Text(value.to_owned());
    let at = now.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let add = |sql, args| GuardedStatement {
        statement: Statement { sql, args },
        expect: RowExpectation::Exactly(1),
    };
    [
        add(
            "INSERT INTO actor_identities(actor_id,actor_kind,created_at,updated_at) VALUES (?,'session',?,?)",
            vec![text(actor.as_str()), text(&at), text(&at)],
        ),
        add(
            "INSERT INTO actor_machine_sessions(central_session_id,launch_machine_id,launch_enrollment_id,launch_agent_session_id,current_machine_id,current_enrollment_id,current_agent_session_id,attachment_generation,workspace_id,agent_program,session_kind,creator_kind,secret_hash,secret_binding_state,session_state,registered_at,created_at,updated_at) VALUES (?,?,?,?,?,?,?,1,?,'codex','ordinary','operator',?,'confirmed','active',?,?,?)",
            vec![
                text(actor.as_str()),
                text(address.machine_id.as_str()),
                text(enrollment.as_str()),
                text(address.session_id.as_str()),
                text(address.machine_id.as_str()),
                text(enrollment.as_str()),
                text(address.session_id.as_str()),
                text(workspace.as_str()),
                text(hash),
                text(&at),
                text(&at),
                text(&at),
            ],
        ),
        add(
            "INSERT INTO actor_session_address_claims(claim_id,central_session_id,machine_id,agent_session_id,created_at,updated_at) VALUES (?,?,?,?,?,?)",
            vec![
                text(actor.as_str()),
                text(actor.as_str()),
                text(address.machine_id.as_str()),
                text(address.session_id.as_str()),
                text(&at),
                text(&at),
            ],
        ),
    ]
}

/// Derive an isolated fixture proof and stored hash from its freshly minted ID.
#[cfg(feature = "session-link-test-support")]
pub fn fixture_session_binding(
    central_session_id: workspace_ids::CentralSessionId,
) -> (central_link_protocol::SessionRequestProof, String) {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    use sha2::{Digest, Sha512};
    let seed = Sha512::new()
        .chain_update(b"switchboard/fixture-session-secret/v1\0")
        .chain_update(central_session_id.as_str().as_bytes())
        .finalize();
    let mut entropy = [0_u8; 32];
    let (secret_bytes, _) = seed.split_at(entropy.len());
    entropy.copy_from_slice(secret_bytes);
    let hash = URL_SAFE_NO_PAD.encode(Sha512::digest(entropy));
    let proof = central_link_protocol::SessionRequestProof {
        central_session_id,
        secret: fleet_identity_protocol::SessionSecret::from_bytes(&entropy),
    };
    (proof, hash)
}

#[cfg(feature = "session-link-test-support")]
pub fn fixture_person_actor(
    actor: &workspace_ids::ActorIdentityId,
    person: &workspace_ids::PersonId,
    now: workspace_model::Timestamp,
) -> central_storage::StatementBatch {
    use central_storage::{
        AlarmUpdate, GuardedStatement, RowExpectation, SqlValue, Statement, StatementBatch,
    };
    let text = |value: &str| SqlValue::Text(value.to_owned());
    let at = now.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let statements = [
        (
            "INSERT INTO actor_identities(actor_id,actor_kind,created_at,updated_at) VALUES (?,'person',?,?)",
            vec![text(actor.as_str()), text(&at), text(&at)],
        ),
        (
            "INSERT INTO actor_persons(actor_id,person_id,created_at,updated_at) VALUES (?,?,?,?)",
            vec![text(actor.as_str()), text(person.as_str()), text(&at), text(&at)],
        ),
    ].into_iter().map(|(sql,args)| GuardedStatement {
        statement: Statement {sql,args},
        expect: RowExpectation::Exactly(1),
    }).collect();
    StatementBatch {
        statements,
        alarm: AlarmUpdate::Unchanged,
    }
}

pub const ORGANIZATION_TABLES: &[&str] = &[
    "actor_delegates",
    "actor_identities",
    "actor_machine_sessions",
    "actor_persons",
    "actor_session_address_claims",
    "actor_session_reattachment_authorizations",
    "actor_workspace_bots",
    "admin_used_requests",
    "approval_applying_time",
    "approval_erased_requests",
    "approval_lifecycle_requests",
    "approval_owner_decision_proposals",
    "approval_request_destinations",
    "approval_requests",
    "approval_router_runs",
    "automation_events",
    "automation_operation_receipts",
    "automation_schedule_runs",
    "automation_schedules",
    "automation_wake_deliveries",
    "automation_wakes",
    "central_revocation_log",
    "directory_workspaces",
    "durable_action_approvals",
    "engine_due_entries",
    "engine_work_attempts",
    "keep_warm_model_overrides",
    "keep_warm_overrides",
    "keep_warm_session_toggles",
    "login_machine_allowances",
    "login_machine_approvals",
    "login_machines",
    "login_used_client_link_jtis",
    "mail_messages",
    "mail_notice_items",
    "mail_notification_window_items",
    "mail_notification_windows",
    "mail_workspace_drains",
    "mcp_connect_grant_prune_watermark",
    "mcp_connect_grant_redemptions",
    "mcp_connected_accounts",
    "mcp_connector_catalog",
    "mcp_operation_audit_log",
    "mcp_operations",
    "mcp_policy_proposals",
    "mcp_tool_approval_details",
    "org_kek_commit_floor",
    "permission_change_events",
    "runtime_request_log",
    "signin_authorization_floors",
    "signin_change_records",
    "signin_organization_identity",
    "signin_person_authorization_floors",
    "ticket_signing_genesis_state",
    "ticket_signing_keys",
    "workspace_bot_approval_requests",
    "workspace_bot_internal_sessions",
    "workspace_collaborations",
    "workspace_governance_events",
    "workspace_mcp_attachments",
    "workspace_mcp_subject_grants",
    "workspace_member_events",
    "workspace_members",
    "workspace_shared_threads",
    "workspace_tool_rules",
];

/// The owning-host fixtures install the due-engine probe migration as well.
pub fn organization_test_tables() -> Vec<&'static str> {
    let mut tables = ORGANIZATION_TABLES.to_vec();
    tables.extend([
        "engine_alarm_only_items",
        "engine_probe_groups",
        "engine_probe_items",
    ]);
    tables.sort_unstable();
    tables
}

pub const WORKSPACE_TABLES: &[&str] = &[
    "workspace_areas",
    "workspace_backlog_items",
    "workspace_changes",
    "workspace_deliverable_dependencies",
    "workspace_deliverable_roles",
    "workspace_deliverables",
    "workspace_initiatives",
    "workspace_issues",
    "workspace_item_references",
    "workspace_links",
    "workspace_post_addressees",
    "workspace_posts",
    "workspace_project_roles",
    "workspace_projects",
    "workspace_read_marks",
    "workspace_request_log",
    "workspace_thread_members",
    "workspace_threads",
    "workspace_work_log_entries",
    "workspace_work_log_tags",
];

/// Inspect named and inline uniqueness using the database's catalog.
pub const BUSINESS_UNIQUENESS: &str = r#"
SELECT tables.name, indexes.name, indexes.origin, CAST(indexes.partial AS TEXT),
       (SELECT group_concat(name) FROM
           (SELECT name FROM pragma_index_info(indexes.name) ORDER BY seqno))
FROM sqlite_schema tables, pragma_index_list(tables.name) indexes
WHERE tables.type = 'table'
  AND tables.name IN (
      'actor_machine_sessions', 'actor_persons', 'actor_session_address_claims',
      'actor_session_reattachment_authorizations', 'approval_request_destinations',
      'durable_action_approvals', 'engine_due_entries', 'login_machine_allowances',
      'workspace_members'
  )
  AND indexes."unique" = 1 AND indexes.origin <> 'pk'
ORDER BY tables.name, indexes.name"#;

pub fn central_business_uniqueness() -> Vec<Vec<central_storage::SqlValue>> {
    use central_storage::SqlValue;
    [
        (
            "actor_machine_sessions",
            "actor_machine_sessions_current_address",
            "current_machine_id,current_agent_session_id",
            false,
        ),
        ("actor_persons", "actor_persons_person", "person_id", false),
        (
            "actor_session_address_claims",
            "actor_session_address_claims_address",
            "machine_id,agent_session_id",
            false,
        ),
        (
            "actor_session_reattachment_authorizations",
            "actor_session_reattachment_authorizations_operation",
            "operation_id",
            false,
        ),
        (
            "approval_request_destinations",
            "approval_destinations_one_people",
            "approval_row_id",
            true,
        ),
        (
            "approval_request_destinations",
            "approval_destinations_people_lookup",
            "organization_id,request_id",
            true,
        ),
        (
            "approval_request_destinations",
            "approval_destinations_position",
            "approval_row_id,position",
            false,
        ),
        (
            "approval_request_destinations",
            "approval_destinations_session",
            "approval_row_id,session_id",
            true,
        ),
        (
            "durable_action_approvals",
            "durable_action_approvals_one_pending_workspace_join",
            "workspace_id,requester_person_id",
            true,
        ),
        (
            "engine_due_entries",
            "engine_due_entries_kind_role_subject",
            "work_kind,entry_role,subject_key",
            false,
        ),
        (
            "login_machine_allowances",
            "login_machine_allowances_machine_workspace",
            "machine_id,workspace_id",
            false,
        ),
        (
            "workspace_members",
            "workspace_members_pair",
            "workspace_id,person_id",
            false,
        ),
    ]
    .into_iter()
    .map(|(table, index, columns, is_partial)| {
        vec![
            SqlValue::Text(table.to_owned()),
            SqlValue::Text(index.to_owned()),
            SqlValue::Text("c".to_owned()),
            SqlValue::Text(u8::from(is_partial).to_string()),
            SqlValue::Text(columns.to_owned()),
        ]
    })
    .collect()
}

pub const WORKSPACE_BOT_TABLE_COLUMNS: &str = "
SELECT tables.name, group_concat(columns.name ORDER BY columns.cid)
FROM sqlite_schema tables, pragma_table_info(tables.name) columns
WHERE tables.type = 'table'
  AND tables.name IN ('actor_workspace_bots', 'approval_requests', 'workspace_bot_approval_requests',
                      'workspace_bot_internal_sessions')
GROUP BY tables.name
ORDER BY tables.name";

pub fn workspace_bot_table_columns() -> Vec<Vec<central_storage::SqlValue>> {
    use central_storage::SqlValue::Text;
    [
        ("actor_workspace_bots", "bot_id,workspace_id,display_name,harness_kind,bot_state,registered_by_person_id,revoked_by_person_id,revoked_at,created_at,updated_at"),
        ("approval_requests", "approval_row_id,workspace_id,origin_kind,machine_id,created_at,updated_at"),
        ("workspace_bot_approval_requests", "approval_request_id,bot_id,bot_session_id,summary,state"),
        ("workspace_bot_internal_sessions", "bot_session_id,bot_id,workspace_id,session_state,started_at,ended_at,created_at,updated_at"),
    ]
    .into_iter()
    .map(|(table, columns)| vec![Text(table.into()), Text(columns.into())])
    .collect()
}

pub const WORKSPACE_BOT_INDEXES: &str = r#"
SELECT tables.name, indexes.name,
       (SELECT group_concat(name) FROM
           (SELECT name FROM pragma_index_info(indexes.name) ORDER BY seqno))
FROM sqlite_schema tables, pragma_index_list(tables.name) indexes
WHERE tables.type = 'table'
  AND tables.name IN ('actor_workspace_bots', 'workspace_bot_internal_sessions', 'workspace_bot_approval_requests')
  AND indexes.origin = 'c'
ORDER BY tables.name, indexes.name"#;

pub fn workspace_bot_indexes() -> Vec<Vec<central_storage::SqlValue>> {
    use central_storage::SqlValue::Text;
    [
        (
            "actor_workspace_bots",
            "actor_workspace_bots_by_workspace",
            "workspace_id,bot_id",
        ),
        (
            "workspace_bot_approval_requests",
            "workspace_bot_approval_requests_by_bot",
            "bot_id,approval_request_id",
        ),
        (
            "workspace_bot_internal_sessions",
            "workspace_bot_internal_sessions_by_bot",
            "bot_id,bot_session_id",
        ),
    ]
    .into_iter()
    .map(|(table, index, columns)| {
        vec![Text(table.into()), Text(index.into()), Text(columns.into())]
    })
    .collect()
}

pub const WORKSPACE_BOT_FOREIGN_KEYS: &str = r#"
SELECT tables.name, fk."from", fk."table", fk."to"
FROM sqlite_schema tables, pragma_foreign_key_list(tables.name) fk
WHERE tables.type = 'table'
  AND tables.name IN ('actor_workspace_bots', 'workspace_bot_internal_sessions', 'workspace_bot_approval_requests')
ORDER BY tables.name, fk."from", fk."table", fk."to""#;

pub fn workspace_bot_foreign_keys() -> Vec<Vec<central_storage::SqlValue>> {
    use central_storage::SqlValue::Text;
    [
        (
            "actor_workspace_bots",
            "bot_id",
            "actor_identities",
            "actor_id",
        ),
        (
            "actor_workspace_bots",
            "workspace_id",
            "directory_workspaces",
            "workspace_id",
        ),
        (
            "workspace_bot_approval_requests",
            "approval_request_id",
            "approval_requests",
            "approval_row_id",
        ),
        (
            "workspace_bot_approval_requests",
            "bot_id",
            "actor_workspace_bots",
            "bot_id",
        ),
        (
            "workspace_bot_approval_requests",
            "bot_session_id",
            "workspace_bot_internal_sessions",
            "bot_session_id",
        ),
        (
            "workspace_bot_internal_sessions",
            "bot_id",
            "actor_workspace_bots",
            "bot_id",
        ),
        (
            "workspace_bot_internal_sessions",
            "workspace_id",
            "directory_workspaces",
            "workspace_id",
        ),
    ]
    .into_iter()
    .map(|(table, from, target_table, to)| {
        vec![
            Text(table.into()),
            Text(from.into()),
            Text(target_table.into()),
            Text(to.into()),
        ]
    })
    .collect()
}

pub const MAIL_MESSAGE_COLUMN_NAMES: &str =
    "SELECT name FROM pragma_table_info('mail_messages') ORDER BY cid";

pub const MAIL_MESSAGE_COLUMNS: &[&str] = &[
    "message_id",
    "sender",
    "target_machine_id",
    "target_session",
    "message_kind",
    "body",
    "state",
    "failure_reason",
    "source_change_id",
    "recipient_actor",
    "source_workspace_id",
    "source_thread_id",
    "created_at",
    "updated_at",
    "cancel_due_at",
    "sender_request_id",
    "delivery_window_ends_at",
    "delivered_arrived_at",
    "seen_completed_at",
    "deadline_settled_at",
    "target_central_session_id",
    "wait_reason",
    "wait_reason_at",
];
