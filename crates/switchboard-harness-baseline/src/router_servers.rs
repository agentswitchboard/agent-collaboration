//! The names of the Router's MCP servers, and how one is recognised in a program's settings.

use serde_json::Value;

/// One group of the Router's own tools. Each is a server.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RouterTools {
    Session,
    Coordination,
    Workspace,
}

impl RouterTools {
    pub const ALL: [Self; 3] = [Self::Session, Self::Coordination, Self::Workspace];

    /// The name in a session that the Router starts or loads. It brings the session's token.
    #[must_use]
    pub const fn session_server(self) -> &'static str {
        match self {
            Self::Session => "router-session",
            Self::Coordination => "router-coordination",
            Self::Workspace => "router-workspace",
        }
    }

    /// The name in a chat that a person opens. It brings no token.
    #[must_use]
    pub const fn plain_server(self) -> &'static str {
        match self {
            Self::Session => "agent-router-session",
            Self::Coordination => "agent-router-coordination",
            Self::Workspace => "agent-router-workspace",
        }
    }
}

/// A Router on this Mac serves its tools below `/mcp` on a loopback address.
#[must_use]
pub fn is_router_address_of_this_mac(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("http://") else {
        return false;
    };
    let (authority, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let Some((host, port)) = authority.rsplit_once(':') else {
        return false;
    };
    port.parse::<u16>().is_ok()
        && (host == "localhost" || host == "127.0.0.1" || host == "[::1]")
        && (path == "/mcp" || path.starts_with("/mcp/"))
}

/// The address of an entry in Claude's or Antigravity's JSON settings that has nothing but an
/// address as its target.
#[must_use]
pub fn json_server_url(entry: &Value) -> Option<&str> {
    if entry.get("command").is_some() {
        return None;
    }
    let mut urls = ["url", "serverUrl", "httpUrl"]
        .into_iter()
        .filter_map(|key| entry.get(key));
    let url = urls.next()?.as_str();
    urls.next().is_none().then_some(url).flatten()
}

#[cfg(test)]
#[path = "router_servers_test.rs"]
mod tests;
