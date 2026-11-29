//! One MCP server a provider session is configured with over HTTP: the name the provider shows
//! for it and the URL it reaches it on.

/// An HTTP MCP server handed to every session the provider opens.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct McpHttpServer {
    pub name: String,
    pub url: String,
}

impl McpHttpServer {
    #[must_use]
    pub fn new(name: impl Into<String>, url: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            url: url.into(),
        }
    }

    /// The ACP form the provider's session requests carry.
    pub(crate) fn into_acp(self) -> agent_client_protocol::schema::v1::McpServer {
        agent_client_protocol::schema::v1::McpServer::Http(
            agent_client_protocol::schema::v1::McpServerHttp::new(self.name, self.url),
        )
    }
}
