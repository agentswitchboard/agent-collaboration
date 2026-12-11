//! `mcp_connector_catalog` (E2) and `mcp_connected_accounts` (E4) rows: the
//! closed scope and ownership unions and the access machine's status are
//! rebuilt from their columns, and any disagreement among them is corrupt.
use super::sql_columns::{
    StoredRow, decode_all, decode_one, integer_value, json_value, optional_text_value, text_value,
    time_value,
};
use central_link_protocol::mcp_control_plane_rpc::{
    AccountOwnership, AccountView, ConnectorDefaults, ConnectorScope, ConnectorView,
};
use central_storage::{GuardedStatement, SqlValue, Statement, StoreFailure};
use fleet_runtime_ports::CentralStore;
use fleet_runtime_ports::guarded_statements::exact;
use fleet_runtime_ports::workspace_decode_error::corrupt;
use workspace_ids::PersonId;
use workspace_model::Timestamp;
use workspace_model::mcp_control_plane::{
    AccountAccessState, AccountCredentialState, AccountOwnershipKind, ConnectorAuthMode,
    ConnectorScopeKind, ConnectorState, McpAccountId, McpBackendKind, McpConnectorId,
    McpToolDescriptors, ToolRuleMode,
};
use workspace_rules::mcp_account_access_machine::McpAccountAccessStatus;

/// One stored connector.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ConnectorRow {
    pub view: ConnectorView,
    pub registered_by: PersonId,
    pub created_at: Timestamp,
}

impl ConnectorRow {
    /// Whether `person` may see the connector at all (personal: its owner
    /// only; workspace-private: members of that workspace, checked by caller).
    pub fn scope(&self) -> &ConnectorScope {
        &self.view.scope
    }
}

fn decode_connector(row: &StoredRow<'_>) -> Result<ConnectorRow, StoreFailure> {
    let scope_kind = row.code("scope_kind", ConnectorScopeKind::from_stored)?;
    let owner: Option<PersonId> = row.optional_parsed("owner_person_id")?;
    let workspace = row.optional_parsed("workspace_id")?;
    let scope = match (scope_kind, owner, workspace) {
        (ConnectorScopeKind::Org, None, None) => ConnectorScope::Org {},
        (ConnectorScopeKind::Personal, Some(owner_person_id), None) => {
            ConnectorScope::Personal { owner_person_id }
        }
        (ConnectorScopeKind::WorkspacePrivate, None, Some(workspace_id)) => {
            ConnectorScope::WorkspacePrivate { workspace_id }
        }
        _ => return Err(corrupt("mcp_connector_catalog.scope_kind")),
    };
    let defaults: ConnectorDefaults = row.json("default_tool_rules_json")?;
    let ceiling = row.optional_code("org_hard_ceiling_mode", ToolRuleMode::from_stored)?;
    if !defaults.default_mode.is_v1()
        || defaults.per_tool.values().any(|mode| !mode.is_v1())
        || ceiling.is_some_and(|mode| !mode.is_v1())
    {
        return Err(corrupt("mcp_connector_catalog.default_tool_rules_json"));
    }
    let tools: McpToolDescriptors = row.json("tool_descriptors_json")?;
    Ok(ConnectorRow {
        view: ConnectorView {
            connector_id: row.parsed("connector_id")?,
            scope,
            display_name: row.text("display_name")?.to_owned(),
            endpoint_url: row.validated("endpoint_url")?,
            backend_kind: row.code("backend_kind", McpBackendKind::from_stored)?,
            auth_mode: row.code("auth_mode", ConnectorAuthMode::from_stored)?,
            defaults,
            org_hard_ceiling: ceiling,
            tools,
            tool_schema_revision: row.counter("tool_schema_revision")?,
            catalog_revision: row.counter("catalog_revision")?,
            state: row.code("state", ConnectorState::from_stored)?,
        },
        registered_by: row.parsed("registered_by_person_id")?,
        created_at: row.time("created_at")?,
    })
}

macro_rules! select_connectors {
    ($filter:literal) => {
        concat!(
            "SELECT connector_id,scope_kind,owner_person_id,workspace_id,display_name,endpoint_url,backend_kind,auth_mode,default_tool_rules_json,org_hard_ceiling_mode,tool_descriptors_json,tool_schema_revision,catalog_revision,state,registered_by_person_id,created_at,updated_at FROM mcp_connector_catalog",
            $filter
        )
    };
}

pub(crate) async fn read_connector(
    host: &impl CentralStore,
    connector: &McpConnectorId,
) -> Result<Option<ConnectorRow>, StoreFailure> {
    let rows = host
        .read(Statement {
            sql: select_connectors!(" WHERE connector_id=?"),
            args: vec![text_value(connector)],
        })
        .await?;
    decode_one(&rows, "mcp_connector_catalog", decode_connector)
}

/// Every connector not removed, in id order; callers filter by scope.
pub(crate) async fn read_live_connectors(
    host: &impl CentralStore,
) -> Result<Vec<ConnectorRow>, StoreFailure> {
    let rows = host
        .read(Statement {
            sql: select_connectors!(" WHERE state<>'removed' ORDER BY connector_id"),
            args: Vec::new(),
        })
        .await?;
    decode_all(&rows, "mcp_connector_catalog", decode_connector)
}

pub(crate) fn plan_insert_connector(row: &ConnectorRow) -> Result<GuardedStatement, StoreFailure> {
    let view = &row.view;
    let (kind, owner, workspace) = match &view.scope {
        ConnectorScope::Org {} => (ConnectorScopeKind::Org, None, None),
        ConnectorScope::Personal { owner_person_id } => {
            (ConnectorScopeKind::Personal, Some(owner_person_id), None)
        }
        ConnectorScope::WorkspacePrivate { workspace_id } => (
            ConnectorScopeKind::WorkspacePrivate,
            None,
            Some(workspace_id),
        ),
    };
    Ok(exact(
        "INSERT INTO mcp_connector_catalog(connector_id,scope_kind,owner_person_id,workspace_id,display_name,endpoint_url,backend_kind,auth_mode,default_tool_rules_json,org_hard_ceiling_mode,tool_descriptors_json,tool_schema_revision,catalog_revision,state,registered_by_person_id,created_at,updated_at) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
        vec![
            text_value(&view.connector_id),
            text_value(kind.as_stored()),
            optional_text_value(owner),
            optional_text_value(workspace),
            text_value(&view.display_name),
            text_value(&view.endpoint_url),
            text_value(view.backend_kind.as_stored()),
            text_value(view.auth_mode.as_stored()),
            json_value(
                &view.defaults,
                "mcp_connector_catalog.default_tool_rules_json",
            )?,
            optional_text_value(view.org_hard_ceiling.map(ToolRuleMode::as_stored)),
            json_value(&view.tools, "mcp_connector_catalog.tool_descriptors_json")?,
            integer_value(
                view.tool_schema_revision,
                "mcp_connector_catalog.tool_schema_revision",
            )?,
            integer_value(
                view.catalog_revision,
                "mcp_connector_catalog.catalog_revision",
            )?,
            text_value(view.state.as_stored()),
            text_value(&row.registered_by),
            time_value(row.created_at),
            time_value(row.created_at),
        ],
    ))
}

/// Replace the tool snapshot exactly when the catalog revision is still the
/// one read; both counters advance together.
pub(crate) fn plan_update_tools(
    connector: &McpConnectorId,
    read_catalog_revision: i64,
    tools: &McpToolDescriptors,
    tool_schema_revision: i64,
    now: Timestamp,
) -> Result<GuardedStatement, StoreFailure> {
    Ok(exact(
        "UPDATE mcp_connector_catalog SET tool_descriptors_json=?,tool_schema_revision=?,catalog_revision=catalog_revision+1,updated_at=? WHERE connector_id=? AND catalog_revision=?",
        vec![
            json_value(tools, "mcp_connector_catalog.tool_descriptors_json")?,
            integer_value(
                tool_schema_revision,
                "mcp_connector_catalog.tool_schema_revision",
            )?,
            time_value(now),
            text_value(connector),
            integer_value(
                read_catalog_revision,
                "mcp_connector_catalog.catalog_revision",
            )?,
        ],
    ))
}

/// One stored account, with its access machine status.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct AccountRow {
    pub view: AccountView,
    pub access: McpAccountAccessStatus,
}

impl AccountRow {
    /// The person who alone binds and approves for it (F-35), if personal.
    pub fn owner(&self) -> Option<&PersonId> {
        match &self.view.ownership {
            AccountOwnership::OrgShared {} => None,
            AccountOwnership::PersonalOwnerOnly { owner_person_id } => Some(owner_person_id),
        }
    }

    /// The view `plan_access_change` writes for a move to `next` that carries
    /// no activation metadata (a disconnect): the access columns move, the
    /// rest is as read.
    pub fn view_after(&self, next: &McpAccountAccessStatus) -> AccountView {
        let (access_state, account_generation, _, _) = access_columns(next);
        AccountView {
            access_state,
            account_generation,
            ..self.view.clone()
        }
    }
}

fn decode_account(row: &StoredRow<'_>) -> Result<AccountRow, StoreFailure> {
    let ownership = match (
        row.code("ownership_kind", AccountOwnershipKind::from_stored)?,
        row.optional_parsed::<PersonId>("owner_person_id")?,
    ) {
        (AccountOwnershipKind::OrgShared, None) => AccountOwnership::OrgShared {},
        (AccountOwnershipKind::PersonalOwnerOnly, Some(owner_person_id)) => {
            AccountOwnership::PersonalOwnerOnly { owner_person_id }
        }
        _ => return Err(corrupt("mcp_connected_accounts.ownership_kind")),
    };
    let generation = row.counter("account_generation")?;
    let pending = row.optional_parsed("pending_ceremony_id")?;
    let last_activated = row.optional_parsed("last_activated_ceremony_id")?;
    let access_state = row.code("access_state", AccountAccessState::from_stored)?;
    let access = match (access_state, pending) {
        (AccountAccessState::Replacing, Some(pending_ceremony)) => {
            McpAccountAccessStatus::Replacing {
                generation,
                pending_ceremony,
                last_activated,
            }
        }
        (AccountAccessState::Connected, pending_ceremony) => McpAccountAccessStatus::Connected {
            generation,
            pending_ceremony,
            last_activated,
        },
        (AccountAccessState::Disconnecting, None) => McpAccountAccessStatus::Disconnecting {
            generation,
            last_activated,
        },
        (AccountAccessState::Disconnected, None) => McpAccountAccessStatus::Disconnected {
            generation,
            last_activated,
        },
        _ => return Err(corrupt("mcp_connected_accounts.access_state")),
    };
    Ok(AccountRow {
        view: AccountView {
            account_id: row.parsed("account_id")?,
            connector_id: row.parsed("connector_id")?,
            ownership,
            provider_subject: row.optional_text("provider_subject")?.map(str::to_owned),
            granted_scopes: row.json("granted_scopes_json")?,
            pinned_hosts: row.json("pinned_hosts_json")?,
            access_state,
            credential_state: row.code("credential_state", AccountCredentialState::from_stored)?,
            account_generation: generation,
        },
        access,
    })
}

macro_rules! select_accounts {
    ($filter:literal) => {
        concat!(
            "SELECT account_id,connector_id,ownership_kind,owner_person_id,provider_subject,granted_scopes_json,pinned_hosts_json,access_state,credential_state,account_generation,pending_ceremony_id,last_activated_ceremony_id,created_at,updated_at FROM mcp_connected_accounts",
            $filter
        )
    };
}

pub(crate) async fn read_account(
    host: &impl CentralStore,
    account: &McpAccountId,
) -> Result<Option<AccountRow>, StoreFailure> {
    let rows = host
        .read(Statement {
            sql: select_accounts!(" WHERE account_id=?"),
            args: vec![text_value(account)],
        })
        .await?;
    decode_one(&rows, "mcp_connected_accounts", decode_account)
}

/// Org accounts and the person's own personal accounts, in id order.
pub(crate) async fn read_accounts_visible_to(
    host: &impl CentralStore,
    person: &PersonId,
) -> Result<Vec<AccountRow>, StoreFailure> {
    let rows = host
        .read(Statement {
            sql: select_accounts!(
                " WHERE ownership_kind='org_shared' OR owner_person_id=? ORDER BY account_id"
            ),
            args: vec![text_value(person)],
        })
        .await?;
    decode_all(&rows, "mcp_connected_accounts", decode_account)
}

pub(crate) fn plan_insert_account(
    row: &AccountRow,
    now: Timestamp,
) -> Result<GuardedStatement, StoreFailure> {
    let (kind, owner) = match &row.view.ownership {
        AccountOwnership::OrgShared {} => (AccountOwnershipKind::OrgShared, None),
        AccountOwnership::PersonalOwnerOnly { owner_person_id } => (
            AccountOwnershipKind::PersonalOwnerOnly,
            Some(owner_person_id),
        ),
    };
    let (state, generation, pending, last) = access_columns(&row.access);
    Ok(exact(
        "INSERT INTO mcp_connected_accounts(account_id,connector_id,ownership_kind,owner_person_id,provider_subject,granted_scopes_json,pinned_hosts_json,access_state,credential_state,account_generation,pending_ceremony_id,last_activated_ceremony_id,created_at,updated_at) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
        vec![
            text_value(&row.view.account_id),
            text_value(&row.view.connector_id),
            text_value(kind.as_stored()),
            optional_text_value(owner),
            optional_text_value(row.view.provider_subject.as_ref()),
            json_value(
                &row.view.granted_scopes,
                "mcp_connected_accounts.granted_scopes_json",
            )?,
            json_value(
                &row.view.pinned_hosts,
                "mcp_connected_accounts.pinned_hosts_json",
            )?,
            text_value(state.as_stored()),
            text_value(row.view.credential_state.as_stored()),
            integer_value(generation, "mcp_connected_accounts.account_generation")?,
            optional_text_value(pending),
            optional_text_value(last),
            time_value(now),
            time_value(now),
        ],
    ))
}

fn access_columns(
    access: &McpAccountAccessStatus,
) -> (
    AccountAccessState,
    i64,
    Option<&workspace_model::mcp_control_plane::McpCeremonyId>,
    Option<&workspace_model::mcp_control_plane::McpCeremonyId>,
) {
    match access {
        McpAccountAccessStatus::Replacing {
            generation,
            pending_ceremony,
            last_activated,
        } => (
            AccountAccessState::Replacing,
            *generation,
            Some(pending_ceremony),
            last_activated.as_ref(),
        ),
        McpAccountAccessStatus::Connected {
            generation,
            pending_ceremony,
            last_activated,
        } => (
            AccountAccessState::Connected,
            *generation,
            pending_ceremony.as_ref(),
            last_activated.as_ref(),
        ),
        McpAccountAccessStatus::Disconnecting {
            generation,
            last_activated,
        } => (
            AccountAccessState::Disconnecting,
            *generation,
            None,
            last_activated.as_ref(),
        ),
        McpAccountAccessStatus::Disconnected {
            generation,
            last_activated,
        } => (
            AccountAccessState::Disconnected,
            *generation,
            None,
            last_activated.as_ref(),
        ),
    }
}

/// Activation metadata Vault reports with an activation.
pub(crate) struct ActivationMetadata<'metadata> {
    pub provider_subject: &'metadata str,
    pub granted_scopes: &'metadata [workspace_model::mcp_control_plane::McpScope],
    pub pinned_hosts: &'metadata [workspace_model::mcp_control_plane::PinnedHost],
}

/// Move `read` to `next` exactly when the stored access columns are still the
/// ones read: the SQL CAS behind ceremony activation and disconnect (F03).
/// Activation also records Vault's metadata and marks the credential active.
pub(crate) fn plan_access_change(
    read: &AccountRow,
    next: &McpAccountAccessStatus,
    activation: Option<ActivationMetadata<'_>>,
    now: Timestamp,
) -> Result<GuardedStatement, StoreFailure> {
    let (read_state, read_generation, read_pending, _) = access_columns(&read.access);
    let (state, generation, pending, last) = access_columns(next);
    let (subject, scopes, hosts, credential) = match activation {
        Some(metadata) => (
            SqlValue::Text(metadata.provider_subject.to_owned()),
            json_value(
                &metadata.granted_scopes,
                "mcp_connected_accounts.granted_scopes_json",
            )?,
            json_value(
                &metadata.pinned_hosts,
                "mcp_connected_accounts.pinned_hosts_json",
            )?,
            AccountCredentialState::Active,
        ),
        None => (
            optional_text_value(read.view.provider_subject.as_ref()),
            json_value(
                &read.view.granted_scopes,
                "mcp_connected_accounts.granted_scopes_json",
            )?,
            json_value(
                &read.view.pinned_hosts,
                "mcp_connected_accounts.pinned_hosts_json",
            )?,
            read.view.credential_state,
        ),
    };
    Ok(exact(
        "UPDATE mcp_connected_accounts SET access_state=?,account_generation=?,pending_ceremony_id=?,last_activated_ceremony_id=?,provider_subject=?,granted_scopes_json=?,pinned_hosts_json=?,credential_state=?,updated_at=? WHERE account_id=? AND access_state=? AND account_generation=? AND pending_ceremony_id IS ?",
        vec![
            text_value(state.as_stored()),
            integer_value(generation, "mcp_connected_accounts.account_generation")?,
            optional_text_value(pending),
            optional_text_value(last),
            subject,
            scopes,
            hosts,
            text_value(credential.as_stored()),
            time_value(now),
            text_value(&read.view.account_id),
            text_value(read_state.as_stored()),
            integer_value(read_generation, "mcp_connected_accounts.account_generation")?,
            optional_text_value(read_pending),
        ],
    ))
}

/// Vault's health projection for exactly one generation: a projection for a
/// generation Central already moved past changes nothing.
pub(crate) fn plan_credential_health(
    account: &McpAccountId,
    generation: i64,
    state: AccountCredentialState,
    now: Timestamp,
) -> Result<GuardedStatement, StoreFailure> {
    Ok(exact(
        "UPDATE mcp_connected_accounts SET credential_state=?,updated_at=? WHERE account_id=? AND account_generation=? AND access_state='connected'",
        vec![
            text_value(state.as_stored()),
            time_value(now),
            text_value(account),
            integer_value(generation, "mcp_connected_accounts.account_generation")?,
        ],
    ))
}

#[cfg(test)]
#[path = "catalog_rows_test.rs"]
mod tests;
