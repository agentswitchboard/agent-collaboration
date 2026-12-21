//! E6 `intent_digest` (`switchboard-mcp-portal` E6, D13): SHA-512, lowercase
//! hex, over the canonical JSON of the eight invocation fields Central approves.
//! Byte-identical to `computeCanonicalIntentDigest` in
//! `switchboard-public/packages/tool-vault-core/src/canonical-intent-digest.ts`:
//! keys sorted by UTF-16 code unit at every depth, no whitespace, strings and
//! numbers in `JSON.stringify` form. That is RFC 8785 (JCS), which Central
//! already uses for request digests. Vault recomputes it from the armed payload
//! and refuses any difference, so Central computes it itself and never takes a
//! caller's.
use central_link_protocol::mcp_control_plane_rpc::McpIntentDigest;
use central_storage::StoreFailure;
use fleet_runtime_ports::workspace_decode_error::corrupt;
use serde::Serialize;
use sha2::{Digest, Sha512};
use workspace_ids::WorkspaceId;
use workspace_model::mcp_control_plane::{
    ConnectorUrl, McpAccountId, McpAttachmentId, McpBackendKind, McpToolName,
};

/// The eight committed invocation fields, named as the TS contract names them.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CanonicalIntent<'intent> {
    pub workspace_id: &'intent WorkspaceId,
    pub attachment_id: &'intent McpAttachmentId,
    /// `None` for a no-auth connector; serialized as `null`.
    pub account_id: Option<&'intent McpAccountId>,
    pub account_generation: i64,
    pub connector_url: &'intent ConnectorUrl,
    pub tool_name: &'intent McpToolName,
    pub canonical_arguments: &'intent serde_json::Value,
    pub backend_kind: McpBackendKind,
}

impl CanonicalIntent<'_> {
    /// The canonical JSON bytes the digest covers.
    pub fn canonical_bytes(&self) -> Result<Vec<u8>, StoreFailure> {
        serde_json_canonicalizer::to_vec(&IntentWire::from(self))
            .map_err(|_| corrupt("mcp_operations.canonical_invocation"))
    }

    /// Lowercase hex SHA-512 of [`Self::canonical_bytes`].
    pub fn digest(&self) -> Result<McpIntentDigest, StoreFailure> {
        format!("{:x}", Sha512::digest(self.canonical_bytes()?))
            .try_into()
            .map_err(|_| corrupt("mcp_operations.intent_digest"))
    }
}

/// The wire spelling: the backend kind is the stored snake_case text the TS
/// contract uses (`remote_mcp` | `saas_api`).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct IntentWire<'intent> {
    workspace_id: &'intent str,
    attachment_id: &'intent str,
    account_id: Option<&'intent str>,
    account_generation: i64,
    connector_url: &'intent str,
    tool_name: &'intent str,
    canonical_arguments: &'intent serde_json::Value,
    backend_kind: &'static str,
}

impl<'intent> From<&'intent CanonicalIntent<'intent>> for IntentWire<'intent> {
    fn from(intent: &'intent CanonicalIntent<'intent>) -> Self {
        Self {
            workspace_id: intent.workspace_id.as_str(),
            attachment_id: intent.attachment_id.as_str(),
            account_id: intent.account_id.map(McpAccountId::as_str),
            account_generation: intent.account_generation,
            connector_url: intent.connector_url.as_str(),
            tool_name: intent.tool_name.as_str(),
            canonical_arguments: intent.canonical_arguments,
            backend_kind: intent.backend_kind.as_stored(),
        }
    }
}

#[cfg(test)]
#[path = "intent_digest_test.rs"]
mod tests;
