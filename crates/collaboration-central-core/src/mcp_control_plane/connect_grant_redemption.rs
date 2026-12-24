//! One grant funds one ceremony. The pre-read gives a typed refusal and the
//! guarded insert closes the race between that read and the account batch.
use super::sql_columns::{decode_one, integer_value, text_value, time_value};
use central_link_protocol::mcp_control_plane_rpc::AccountOwnership;
use central_storage::{GuardedStatement, Statement, StoreFailure};
use fleet_runtime_ports::{
    CentralStore,
    guarded_statements::{any, exact},
};
use fleet_signin::mcp_connect_grant_token::VerifiedMcpConnectGrant;
use workspace_ids::RequestId;
use workspace_model::{
    Timestamp,
    mcp_control_plane::{McpAccountId, McpCeremonyId, McpConnectorId},
};

pub(super) struct GrantedConnect {
    pub operation_id: RequestId,
    pub connector_id: McpConnectorId,
    pub ownership: AccountOwnership,
    pub reconnect_account_id: Option<McpAccountId>,
    pub proof: VerifiedMcpConnectGrant,
}

/// The primary-key lookup for one grant's receipt.
pub(super) fn redeemed_lookup(jti: &str) -> Statement {
    Statement {
        sql: "SELECT 1 FROM mcp_connect_grant_redemptions WHERE jti=?",
        args: vec![text_value(jti)],
    }
}

pub(super) async fn grant_redeemed(
    host: &impl CentralStore,
    grant: &VerifiedMcpConnectGrant,
) -> Result<bool, StoreFailure> {
    let rows = host.read(redeemed_lookup(grant.jti())).await?;
    Ok(!rows.rows.is_empty())
}

/// Remove at most 64 receipts whose grants can no longer verify, oldest first.
/// Both the verifier and `prepare_account_ceremony` require `now < exp`, so a
/// receipt with `expires_at <= now` guards nothing. A retry after expiry
/// recovers its answer from `runtime_request_log`, never from this table.
pub(super) fn plan_prune_expired_redemptions(
    now: Timestamp,
) -> Result<GuardedStatement, StoreFailure> {
    Ok(any(
        "DELETE FROM mcp_connect_grant_redemptions WHERE rowid IN (SELECT rowid FROM mcp_connect_grant_redemptions WHERE expires_at <= ? ORDER BY expires_at ASC LIMIT 64)",
        vec![integer_value(
            now.timestamp(),
            "mcp_connect_grant_redemptions.expires_at",
        )?],
    ))
}

/// The organization's prune floor: the time through which receipts may have
/// been discarded.
pub(super) fn pruned_through_lookup() -> Statement {
    Statement {
        sql: "SELECT pruned_through FROM mcp_connect_grant_prune_watermark WHERE singleton_slot = 'org'",
        args: Vec::new(),
    }
}

/// Whether the grant expires at or before the prune floor. Its receipt may be
/// gone, so it is refused as spent whatever the clock now reads.
pub(super) async fn grant_covered_by_prune_watermark(
    host: &impl CentralStore,
    grant: &VerifiedMcpConnectGrant,
) -> Result<bool, StoreFailure> {
    let rows = host.read(pruned_through_lookup()).await?;
    let pruned_through = decode_one(&rows, "mcp_connect_grant_prune_watermark", |row| {
        row.integer("pruned_through")
    })?;
    Ok(pruned_through.is_some_and(|through| grant.expires_at().0 <= through))
}

/// Raise the prune floor to `now`; it never moves back.
pub(super) fn plan_advance_prune_watermark(
    id: String,
    now: Timestamp,
) -> Result<GuardedStatement, StoreFailure> {
    Ok(exact(
        "INSERT INTO mcp_connect_grant_prune_watermark(id,singleton_slot,pruned_through,created_at,updated_at) VALUES (?,'org',?,?,?) ON CONFLICT(singleton_slot) DO UPDATE SET pruned_through=MAX(pruned_through,excluded.pruned_through),updated_at=excluded.updated_at",
        vec![
            text_value(id),
            integer_value(
                now.timestamp(),
                "mcp_connect_grant_prune_watermark.pruned_through",
            )?,
            time_value(now),
            time_value(now),
        ],
    ))
}

/// The one receipt for this grant. It inserts nothing, and so fails the batch,
/// when the grant was already redeemed or a concurrent batch raised the prune
/// floor to its expiry.
pub(super) fn plan_redemption(
    grant: &VerifiedMcpConnectGrant,
    operation: &RequestId,
    ceremony: &McpCeremonyId,
    now: Timestamp,
) -> Result<GuardedStatement, StoreFailure> {
    let expires_at = integer_value(
        grant.expires_at().0,
        "mcp_connect_grant_redemptions.expires_at",
    )?;
    Ok(exact(
        "INSERT INTO mcp_connect_grant_redemptions(jti,person_id,operation_id,ceremony_id,expires_at,redeemed_at) SELECT ?,?,?,?,?,? WHERE NOT EXISTS (SELECT 1 FROM mcp_connect_grant_prune_watermark WHERE singleton_slot = 'org' AND pruned_through >= ?) ON CONFLICT(jti) DO NOTHING",
        vec![
            text_value(grant.jti()),
            text_value(grant.person_id()),
            text_value(operation),
            text_value(ceremony),
            expires_at.clone(),
            time_value(now),
            expires_at,
        ],
    ))
}

#[cfg(any(test, feature = "test-support"))]
impl<Host: CentralStore> super::McpControlPlane<'_, Host> {
    /// Fixture setup for catalog and membership tests below the person link.
    pub async fn start_account_connect(
        &self,
        person: &workspace_ids::PersonId,
        authority: super::CatalogAuthority,
        connector: &McpConnectorId,
        ownership: AccountOwnership,
        reconnect: Option<&McpAccountId>,
        now: Timestamp,
    ) -> Result<central_link_protocol::mcp_control_plane_rpc::McpPersonReply, StoreFailure> {
        use central_link_protocol::mcp_control_plane_rpc::ConnectorScope;
        let scope = super::catalog_rows::read_connector(self.host, connector)
            .await?
            .and_then(|row| match row.view.scope {
                ConnectorScope::WorkspacePrivate { workspace_id } => Some(workspace_id),
                ConnectorScope::Org {} | ConnectorScope::Personal { .. } => None,
            });
        let operation_id: RequestId = self.mint()?;
        let proof = VerifiedMcpConnectGrant::for_test(
            operation_id
                .as_str()
                .parse()
                .map_err(|_| StoreFailure::Unavailable)?,
            person.clone(),
            self.organization.clone(),
            scope,
            fleet_identity_protocol::UnixSeconds(now.timestamp() + 60),
        );
        self.prepare_account_ceremony(
            person,
            authority,
            GrantedConnect {
                operation_id,
                connector_id: connector.clone(),
                ownership,
                reconnect_account_id: reconnect.cloned(),
                proof,
            },
            now,
        )
        .await
    }
}
