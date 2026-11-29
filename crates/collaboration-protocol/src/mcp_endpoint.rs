//! The collaboration API's three MCP endpoints (R17): each serves only its group's tools, and
//! which ones a client reaches is set by its configuration.
use serde::{Deserialize, Serialize};

/// The path the session tools are served on.
pub const SESSION_MCP_PATH: &str = "/mcp/session";
/// The path the coordination (direct-message) tools are served on.
pub const COORDINATION_MCP_PATH: &str = "/mcp/coordination";
/// The path the workspace (Central-backed board) tools are served on.
pub const WORKSPACE_MCP_PATH: &str = "/mcp/workspace";

/// One of the collaboration API's MCP endpoints, named the same by server, client and manifest.
#[derive(schemars::JsonSchema, Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum McpEndpoint {
    /// Sessions, providers, conversations and the carrier tools.
    Session,
    /// Direct messages between sessions.
    Coordination,
    /// The Central-backed workspace, board, work-trail and inbox tools.
    Workspace,
}

impl McpEndpoint {
    /// Every endpoint, in the order the manifest lists them.
    pub const ALL: [Self; 3] = [Self::Session, Self::Coordination, Self::Workspace];

    /// The HTTP path this endpoint is served on.
    #[must_use]
    pub const fn path(self) -> &'static str {
        match self {
            Self::Session => SESSION_MCP_PATH,
            Self::Coordination => COORDINATION_MCP_PATH,
            Self::Workspace => WORKSPACE_MCP_PATH,
        }
    }
}
