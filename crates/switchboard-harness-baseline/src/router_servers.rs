//! The names of the Router's MCP servers, and how one is recognised in a program's settings.

use serde_json::{Map, Value};
use std::net::SocketAddr;

/// The server that relays to the workspace's shared MCP servers. Only a session has it.
pub const CONNECTORS_SERVER: &str = "agent-router-connectors";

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

/// Whether `name` is one that the Router gives to a server of its own.
#[must_use]
pub fn is_router_server(name: &str) -> bool {
    name == CONNECTORS_SERVER
        || RouterTools::ALL
            .iter()
            .any(|tools| name == tools.session_server() || name == tools.plain_server())
}

/// Eight lowercase hexadecimal digits: how Antigravity tells two servers of one name apart.
fn is_server_hash(text: &str) -> bool {
    text.len() == 8
        && text
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// Whether `folder` is what Antigravity keeps about a server of a session that the Router
/// started: the server's name, `_` and a hash of its address.
#[must_use]
pub fn is_antigravity_mcp_cache(folder: &str) -> bool {
    folder.rsplit_once('_').is_some_and(|(server, hash)| {
        is_server_hash(hash)
            && (server == CONNECTORS_SERVER
                || RouterTools::ALL
                    .iter()
                    .any(|tools| server == tools.session_server()))
    })
}

/// Where this Mac's Router serves its own tools.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RouterEndpoints {
    address: SocketAddr,
    session: String,
    coordination: String,
    workspace: String,
}

impl RouterEndpoints {
    /// The Router that listens at `address` and serves each group at `path_of` it.
    #[must_use]
    pub fn at(address: SocketAddr, path_of: impl Fn(RouterTools) -> &'static str) -> Self {
        let url = |tools| format!("http://{address}{}", path_of(tools));
        Self {
            address,
            session: url(RouterTools::Session),
            coordination: url(RouterTools::Coordination),
            workspace: url(RouterTools::Workspace),
        }
    }

    #[must_use]
    pub fn url(&self, tools: RouterTools) -> &str {
        match tools {
            RouterTools::Session => &self.session,
            RouterTools::Coordination => &self.coordination,
            RouterTools::Workspace => &self.workspace,
        }
    }

    /// Whether `url` leads to this Router, under any path and any name of this Mac.
    #[must_use]
    pub fn serves(&self, url: &str) -> bool {
        let Some((scheme, rest)) = url.split_once("://") else {
            return false;
        };
        let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
        let Some((host, port)) = authority.rsplit_once(':') else {
            return false;
        };
        scheme.eq_ignore_ascii_case("http")
            && port.parse() == Ok(self.address.port())
            && (host.eq_ignore_ascii_case("localhost")
                || host
                    .trim_matches(['[', ']'])
                    .parse()
                    .is_ok_and(|ip: std::net::IpAddr| ip.is_loopback()))
    }

    /// Whether a server's settings name this Router: as its address, or in the arguments of a
    /// command that connects to it.
    pub(crate) fn serves_entry<'a>(&self, mut texts: impl Iterator<Item = &'a str>) -> bool {
        texts.any(|text| self.serves(text))
    }
}

/// What stands under one of the plain names in a person's settings.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlainServer {
    /// It leads to the running Router.
    Current,
    /// It leads to this Mac's Router at an earlier port or path.
    Earlier,
    /// The person's own: another machine, or a command. It is never changed.
    Persons,
}

impl RouterEndpoints {
    /// What an entry with only the address `url` is. `None` is an entry without one.
    #[must_use]
    pub fn plain_server(&self, tools: RouterTools, url: Option<&str>) -> PlainServer {
        match url {
            Some(url) if self.serves(url) && path_of(url) == path_of(self.url(tools)) => {
                PlainServer::Current
            }
            Some(url) if is_router_address_of_this_mac(url) => PlainServer::Earlier,
            Some(_) | None => PlainServer::Persons,
        }
    }
}

fn path_of(url: &str) -> Option<&str> {
    let rest = url.split_once("://")?.1;
    rest.find('/').and_then(|at| rest.get(at..))
}

/// A Router on this Mac serves its tools below `/mcp` on a loopback address.
pub(crate) fn is_router_address_of_this_mac(url: &str) -> bool {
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

/// Every address or argument by which a server's JSON settings can name its target.
fn targets(entry: &Value) -> impl Iterator<Item = &str> {
    ["url", "serverUrl", "httpUrl"]
        .into_iter()
        .filter_map(|key| entry.get(key)?.as_str())
        .chain(
            entry
                .get("args")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str),
        )
}

/// Leaves out every server that is the Router's: one with a name of ours, or any with this
/// Router's address. A session gets the Router's own set beside these settings.
pub fn drop_router_servers(servers: &mut Map<String, Value>, router: Option<&RouterEndpoints>) {
    servers.retain(|name, entry| {
        !is_router_server(name) && !router.is_some_and(|router| router.serves_entry(targets(entry)))
    });
}

#[cfg(test)]
#[path = "router_servers_test.rs"]
mod tests;
