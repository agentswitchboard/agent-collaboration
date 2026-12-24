//! Connectors and connected accounts (E2, E4; D8, D12, Sol F03): who may
//! register and see a connector, the ceremony-fenced connect saga, the
//! generation-fenced disconnect saga, and Vault's health projection. Every
//! account move goes through the access machine and commits as one SQL CAS.
use super::caller_standing::active_member_generation;
use super::catalog_rows::{
    AccountRow, ActivationMetadata, ConnectorRow, plan_access_change, plan_credential_health,
    plan_insert_account, plan_insert_connector, plan_update_tools, read_account,
    read_accounts_visible_to, read_connector, read_live_connectors,
};
use super::connect_grant_redemption::{
    GrantedConnect, grant_covered_by_prune_watermark, grant_redeemed, plan_advance_prune_watermark,
    plan_prune_expired_redemptions, plan_redemption,
};
use super::control_plane::{Committed, McpControlPlane};
use super::person_write_authority::may_write_account;
use central_link_protocol::mcp_control_plane_rpc::{
    AccountView, ConnectorDefaults, ConnectorScope, ConnectorView, McpPersonRefusal,
    McpPersonReply, McpPortalRefusal, McpPortalReply, PreparedCeremony,
};
use central_storage::StoreFailure;
use fleet_runtime_ports::CentralStore;
use fleet_runtime_ports::workspace_decode_error::corrupt;
use workspace_ids::{PersonId, WorkspaceId};
use workspace_model::Timestamp;
use workspace_model::mcp_control_plane::{
    AccountAccessState, AccountCredentialState, ConnectorAuthMode, ConnectorState, ConnectorUrl,
    McpAccountId, McpBackendKind, McpCeremonyId, McpConnectorId, McpScope, McpToolDescriptor,
    McpToolDescriptors, PinnedHost, ToolRuleMode,
};
use workspace_rules::mcp_account_access_machine::{
    McpAccountAccessEffect, McpAccountAccessEvent, McpAccountAccessMachine,
    McpAccountAccessOutcomeError, McpAccountAccessRefusal, McpAccountAccessStatus,
};

fn refused(reason: McpPersonRefusal) -> McpPersonReply {
    McpPersonReply::Refused { reason }
}

/// What a person may do in the organization's MCP catalog.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CatalogAuthority {
    /// Org Owner or Manager: org connectors and org-shared accounts.
    pub manages_organization: bool,
}

/// One connector registration.
pub struct ConnectorRegistration {
    pub scope: ConnectorScope,
    pub display_name: String,
    pub endpoint_url: ConnectorUrl,
    pub backend_kind: McpBackendKind,
    pub auth_mode: ConnectorAuthMode,
    pub defaults: ConnectorDefaults,
    pub org_hard_ceiling: Option<ToolRuleMode>,
    pub tools: McpToolDescriptors,
}

impl<Host: CentralStore> McpControlPlane<'_, Host> {
    /// Whether `person` may see `connector` (C1: org connectors are visible
    /// org-wide but usable only once attached; personal ones only to their
    /// owner; workspace-private ones only to that workspace's members).
    pub(crate) async fn sees_connector(
        &self,
        person: &PersonId,
        connector: &ConnectorRow,
    ) -> Result<bool, StoreFailure> {
        Ok(match connector.scope() {
            ConnectorScope::Org {} => true,
            ConnectorScope::Personal { owner_person_id } => owner_person_id == person,
            ConnectorScope::WorkspacePrivate { workspace_id } => {
                active_member_generation(self.host, self.organization, workspace_id, person)
                    .await?
                    .is_some()
            }
        })
    }

    pub async fn register_connector(
        &self,
        person: &PersonId,
        authority: CatalogAuthority,
        registration: ConnectorRegistration,
        now: Timestamp,
    ) -> Result<McpPersonReply, StoreFailure> {
        if !self
            .may_write_catalog(person, authority, &registration.scope)
            .await?
        {
            return Ok(refused(McpPersonRefusal::NotPermitted));
        }
        if !registration.defaults.default_mode.is_v1()
            || registration
                .defaults
                .per_tool
                .values()
                .any(|mode| !mode.is_v1())
            || registration
                .org_hard_ceiling
                .is_some_and(|mode| !mode.is_v1())
        {
            return Ok(refused(McpPersonRefusal::ModeNotAvailable));
        }
        let display_name = registration.display_name.trim();
        if display_name.is_empty() || display_name.len() > 200 {
            return Ok(refused(McpPersonRefusal::InvalidRequest));
        }
        // Central issues every revision: the first snapshot is revision 1, the
        // connector's first catalog revision, whatever the reporter sent.
        let tools = McpToolDescriptors::try_from(
            Vec::from(registration.tools)
                .into_iter()
                .map(|tool| McpToolDescriptor {
                    schema_revision: 1,
                    ..tool
                })
                .collect::<Vec<_>>(),
        )
        .map_err(|_| corrupt("mcp_connector_catalog.tool_descriptors_json"))?;
        let row = ConnectorRow {
            view: ConnectorView {
                connector_id: self.mint()?,
                scope: registration.scope,
                display_name: display_name.to_owned(),
                endpoint_url: registration.endpoint_url,
                backend_kind: registration.backend_kind,
                auth_mode: registration.auth_mode,
                defaults: registration.defaults,
                org_hard_ceiling: registration.org_hard_ceiling,
                tools,
                tool_schema_revision: 1,
                catalog_revision: 1,
                state: ConnectorState::Registered,
            },
            registered_by: person.clone(),
            created_at: now,
        };
        let answer = McpPersonReply::Connector {
            connector: Box::new(row.view.clone()),
        };
        self.stage_person_answer(&answer)?;
        if self
            .commit(vec![plan_insert_connector(&row)?], false)
            .await?
            == Committed::Raced
        {
            return Ok(refused(McpPersonRefusal::Conflict));
        }
        Ok(answer)
    }

    /// Record the upstream's current tools: a new or changed tool takes a new
    /// per-tool schema revision, so it fails closed until each workspace
    /// reviews it, while unchanged tools keep theirs (program design §5).
    pub async fn update_connector_tools(
        &self,
        person: &PersonId,
        authority: CatalogAuthority,
        connector: &McpConnectorId,
        expected_catalog_revision: i64,
        reported: McpToolDescriptors,
        now: Timestamp,
    ) -> Result<McpPersonReply, StoreFailure> {
        let Some(row) = read_connector(self.host, connector).await? else {
            return Ok(refused(McpPersonRefusal::NotFound));
        };
        if !self
            .may_write_catalog(person, authority, row.scope())
            .await?
        {
            return Ok(refused(McpPersonRefusal::NotPermitted));
        }
        if row.view.catalog_revision != expected_catalog_revision {
            return Ok(refused(McpPersonRefusal::StaleRevision));
        }
        // Each tool's revision is Central's, never the reporter's: unchanged
        // keeps it; changed, new or reintroduced after removal takes this
        // update's catalog revision. Every revision the connector ever issued
        // is at most its catalog revision then, so a new one is strictly
        // greater and no workspace's earlier review can match it (E2, E5, R3).
        let next_revision = u32::try_from(row.view.catalog_revision + 1)
            .map_err(|_| corrupt("mcp_connector_catalog.catalog_revision"))?;
        let mut tools = Vec::new();
        let mut changed = false;
        for mut tool in Vec::from(reported) {
            match row.view.tools.find(&tool.tool_name) {
                Some(known)
                    if known.input_schema == tool.input_schema
                        && known.required_scopes == tool.required_scopes =>
                {
                    tool.schema_revision = known.schema_revision;
                }
                Some(_) | None => {
                    tool.schema_revision = next_revision;
                    changed = true;
                }
            }
            tools.push(tool);
        }
        changed |= row
            .view
            .tools
            .tools()
            .iter()
            .any(|known| !tools.iter().any(|tool| tool.tool_name == known.tool_name));
        let tools = McpToolDescriptors::try_from(tools)
            .map_err(|_| corrupt("mcp_connector_catalog.tool_descriptors_json"))?;
        let schema_revision = row.view.tool_schema_revision + i64::from(changed);
        let statement = plan_update_tools(
            connector,
            row.view.catalog_revision,
            &tools,
            schema_revision,
            now,
        )?;
        // Exactly what `plan_update_tools` writes: both counters advance.
        let answer = McpPersonReply::Connector {
            connector: Box::new(ConnectorView {
                tools,
                tool_schema_revision: schema_revision,
                catalog_revision: row.view.catalog_revision + 1,
                ..row.view
            }),
        };
        self.stage_person_answer(&answer)?;
        if self.commit(vec![statement], false).await? == Committed::Raced {
            return Ok(refused(McpPersonRefusal::StaleRevision));
        }
        Ok(answer)
    }

    pub async fn list_connectors(
        &self,
        person: &PersonId,
        workspace: Option<&WorkspaceId>,
    ) -> Result<McpPersonReply, StoreFailure> {
        let mut connectors = Vec::new();
        for row in read_live_connectors(self.host).await? {
            let in_workspace = match (workspace, row.scope()) {
                (Some(workspace), ConnectorScope::WorkspacePrivate { workspace_id }) => {
                    workspace_id == workspace
                }
                _ => true,
            };
            if in_workspace && self.sees_connector(person, &row).await? {
                connectors.push(row.view);
            }
        }
        Ok(McpPersonReply::Connectors { connectors })
    }

    pub async fn list_accounts(&self, person: &PersonId) -> Result<McpPersonReply, StoreFailure> {
        Ok(McpPersonReply::Accounts {
            accounts: read_accounts_visible_to(self.host, person)
                .await?
                .into_iter()
                .map(|row| row.view)
                .collect(),
        })
    }

    /// Start a connect or reconnect ceremony: Central records the one ceremony
    /// allowed to activate and tells Vault the generations it fences.
    pub(super) async fn prepare_account_ceremony(
        &self,
        person: &PersonId,
        authority: CatalogAuthority,
        request: GrantedConnect,
        now: Timestamp,
    ) -> Result<McpPersonReply, StoreFailure> {
        let GrantedConnect {
            operation_id,
            connector_id,
            ownership,
            reconnect_account_id,
            proof,
        } = request;
        let connector = &connector_id;
        let reconnect = reconnect_account_id.as_ref();
        if proof.person_id() != person
            || proof.organization_id() != self.organization
            || now.timestamp() >= proof.expires_at().0
            || grant_covered_by_prune_watermark(self.host, &proof).await?
        {
            return Ok(refused(McpPersonRefusal::InvalidConnectGrant));
        }
        let Some(connector_row) = read_connector(self.host, connector).await? else {
            return Ok(refused(McpPersonRefusal::NotFound));
        };
        if !self
            .may_connect(person, authority, &connector_row, &ownership)
            .await?
        {
            return Ok(refused(McpPersonRefusal::NotPermitted));
        }
        let expected_workspace = match connector_row.scope() {
            ConnectorScope::WorkspacePrivate { workspace_id } => Some(workspace_id),
            ConnectorScope::Org {} | ConnectorScope::Personal { .. } => None,
        };
        if proof.workspace_id() != expected_workspace || grant_redeemed(self.host, &proof).await? {
            return Ok(refused(McpPersonRefusal::InvalidConnectGrant));
        }
        // A no-auth connector has no account at all.
        if connector_row.view.auth_mode == ConnectorAuthMode::NoAuth
            || connector_row.view.state != ConnectorState::Registered
        {
            return Ok(refused(McpPersonRefusal::InvalidBinding));
        }
        let ceremony: McpCeremonyId = self.mint()?;
        let (read, account_id) = match reconnect {
            Some(account) => {
                let Some(row) = read_account(self.host, account).await? else {
                    return Ok(refused(McpPersonRefusal::NotFound));
                };
                if row.view.ownership != ownership || row.view.connector_id != *connector {
                    return Ok(refused(McpPersonRefusal::NotPermitted));
                }
                (Some(row), account.clone())
            }
            None => (None, self.mint()?),
        };
        let (status, effects) = match &read {
            Some(row) => match McpAccountAccessMachine::apply(
                &row.access,
                McpAccountAccessEvent::StartCeremony {
                    ceremony: ceremony.clone(),
                },
            ) {
                Ok(moved) => moved,
                Err(_) => return Ok(refused(McpPersonRefusal::AlreadyTerminal)),
            },
            None => {
                let status = McpAccountAccessStatus::new_awaiting_ceremony(ceremony.clone());
                (
                    status,
                    vec![McpAccountAccessEffect::CeremonyPrepared {
                        ceremony: ceremony.clone(),
                        expected_prior_generation: 0,
                        target_generation: 1,
                    }],
                )
            }
        };
        let Some(McpAccountAccessEffect::CeremonyPrepared {
            expected_prior_generation,
            target_generation,
            ..
        }) = effects.into_iter().next()
        else {
            return Err(fleet_runtime_ports::workspace_decode_error::corrupt(
                "mcp_connected_accounts.access_state",
            ));
        };
        let statement = match &read {
            Some(row) => plan_access_change(row, &status, None, now)?,
            None => plan_insert_account(
                &AccountRow {
                    view: AccountView {
                        account_id: account_id.clone(),
                        connector_id: connector.clone(),
                        ownership,
                        provider_subject: None,
                        granted_scopes: Vec::new(),
                        pinned_hosts: Vec::new(),
                        access_state: AccountAccessState::Replacing,
                        credential_state: AccountCredentialState::Active,
                        account_generation: 0,
                    },
                    access: status,
                },
                now,
            )?,
        };
        // The floor rises before the prune, so a receipt is only discarded once
        // the floor refuses its grant. The guarded insert rechecks the floor.
        let advance = plan_advance_prune_watermark(self.mint()?, now)?;
        let prune = plan_prune_expired_redemptions(now)?;
        let redeem = plan_redemption(&proof, &operation_id, &ceremony, now)?;
        let answer = McpPersonReply::CeremonyPrepared {
            ceremony: PreparedCeremony {
                account_id,
                ceremony_id: ceremony,
                expected_prior_generation,
                target_generation,
            },
        };
        self.stage_person_answer(&answer)?;
        if self
            .commit(vec![advance, prune, redeem, statement], false)
            .await?
            == Committed::Raced
        {
            if grant_redeemed(self.host, &proof).await?
                || grant_covered_by_prune_watermark(self.host, &proof).await?
            {
                return Ok(refused(McpPersonRefusal::InvalidConnectGrant));
            }
            return Ok(refused(McpPersonRefusal::StaleRevision));
        }
        Ok(answer)
    }

    /// Disconnect: bump to the disconnect generation and invalidate any
    /// ceremony in one CAS; Vault then purges at that generation.
    pub async fn disconnect_account(
        &self,
        person: &PersonId,
        authority: CatalogAuthority,
        account: &McpAccountId,
        now: Timestamp,
    ) -> Result<McpPersonReply, StoreFailure> {
        let Some(row) = read_account(self.host, account).await? else {
            return Ok(refused(McpPersonRefusal::NotFound));
        };
        if !may_write_account(person, authority, &row) {
            return Ok(refused(McpPersonRefusal::NotPermitted));
        }
        let Ok((status, _)) =
            McpAccountAccessMachine::apply(&row.access, McpAccountAccessEvent::DisconnectAccount)
        else {
            return Ok(refused(McpPersonRefusal::AlreadyTerminal));
        };
        let answer = McpPersonReply::Account {
            account: row.view_after(&status),
        };
        self.stage_person_answer(&answer)?;
        if self
            .commit(vec![plan_access_change(&row, &status, None, now)?], false)
            .await?
            == Committed::Raced
        {
            return Ok(refused(McpPersonRefusal::StaleRevision));
        }
        Ok(answer)
    }

    /// Vault's conditional activation (F03): the lost-ack retry of the exact
    /// last activation is idempotent; anything not the pending ceremony at the
    /// expected generation is `StaleOrCancelledCeremony` and changes nothing.
    #[expect(
        clippy::too_many_arguments,
        reason = "the activation carries Vault's report"
    )]
    pub async fn activate_account(
        &self,
        account: &McpAccountId,
        ceremony: &McpCeremonyId,
        expected_prior_generation: i64,
        target_generation: i64,
        provider_subject: &str,
        granted_scopes: &[McpScope],
        pinned_hosts: &[PinnedHost],
        now: Timestamp,
    ) -> Result<McpPortalReply, StoreFailure> {
        let Some(row) = read_account(self.host, account).await? else {
            return Ok(McpPortalReply::Refused {
                reason: McpPortalRefusal::AccountNotFound,
            });
        };
        let stale = McpPortalReply::Refused {
            reason: McpPortalRefusal::StaleOrCancelledCeremony,
        };
        let (status, effects) = match McpAccountAccessMachine::apply(
            &row.access,
            McpAccountAccessEvent::ActivateAccount {
                ceremony: ceremony.clone(),
                expected_prior_generation,
                target_generation,
            },
        ) {
            Ok(moved) => moved,
            Err(
                McpAccountAccessOutcomeError::Refused(
                    McpAccountAccessRefusal::StaleOrCancelledCeremony,
                )
                | McpAccountAccessOutcomeError::Refused(_)
                | McpAccountAccessOutcomeError::NotAllowed,
            ) => return Ok(stale),
        };
        let already = effects
            .iter()
            .any(|effect| matches!(effect, McpAccountAccessEffect::AlreadyActivated { .. }));
        if !already {
            let metadata = ActivationMetadata {
                provider_subject,
                granted_scopes,
                pinned_hosts,
            };
            if self
                .commit(
                    vec![plan_access_change(&row, &status, Some(metadata), now)?],
                    false,
                )
                .await?
                == Committed::Raced
            {
                return Ok(stale);
            }
        }
        Ok(McpPortalReply::AccountActivated {
            account_id: account.clone(),
            account_generation: status.generation(),
            already_activated: already,
        })
    }

    /// Vault purged at `disconnect_generation`: complete only at that exact
    /// generation, so a late completion never undoes a newer connection.
    pub async fn complete_disconnect(
        &self,
        account: &McpAccountId,
        disconnect_generation: i64,
        now: Timestamp,
    ) -> Result<McpPortalReply, StoreFailure> {
        let Some(row) = read_account(self.host, account).await? else {
            return Ok(McpPortalReply::Refused {
                reason: McpPortalRefusal::AccountNotFound,
            });
        };
        let stale = McpPortalReply::Refused {
            reason: McpPortalRefusal::StaleDisconnectCompletion,
        };
        if matches!(row.access, McpAccountAccessStatus::Disconnected { generation, .. } if generation == disconnect_generation)
        {
            return Ok(McpPortalReply::DisconnectCompleted {
                account_id: account.clone(),
            });
        }
        let Ok((status, _)) = McpAccountAccessMachine::apply(
            &row.access,
            McpAccountAccessEvent::CompleteDisconnect {
                disconnect_generation,
            },
        ) else {
            return Ok(stale);
        };
        if self
            .commit(vec![plan_access_change(&row, &status, None, now)?], false)
            .await?
            == Committed::Raced
        {
            return Ok(stale);
        }
        Ok(McpPortalReply::DisconnectCompleted {
            account_id: account.clone(),
        })
    }

    /// Vault's token health for one generation. It never touches the
    /// generation, so a background refresh never stales a pending approval.
    pub async fn project_credential_health(
        &self,
        account: &McpAccountId,
        generation: i64,
        state: AccountCredentialState,
        now: Timestamp,
    ) -> Result<McpPortalReply, StoreFailure> {
        if self
            .commit(
                vec![plan_credential_health(account, generation, state, now)?],
                false,
            )
            .await?
            == Committed::Raced
        {
            return Ok(McpPortalReply::Refused {
                reason: McpPortalRefusal::AccountNotFound,
            });
        }
        Ok(McpPortalReply::CredentialHealthProjected {
            account_id: account.clone(),
        })
    }
}
