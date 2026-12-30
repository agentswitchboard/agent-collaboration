//! Session-scoped MCP settings; no global configuration writes or tool execution.
use crate::AcpSchemaCatalog;
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path};

#[derive(Debug, thiserror::Error)]
pub enum McpConfigurationError {
    #[error("invalid ACP MCP server configuration")]
    InvalidParameters,
    #[error("MCP transport is not supported")]
    UnsupportedTransport,
    #[error("duplicate MCP server or environment name")]
    DuplicateName,
    #[error("ACP schema unavailable")]
    SchemaUnavailable,
}
/// Intentionally lacks Debug: environment values may contain credentials.
#[derive(Clone, PartialEq, Eq)]
pub struct McpConfiguration {
    servers: BTreeMap<String, McpServerConfig>,
}
#[derive(Clone, PartialEq, Eq)]
struct StdioServer {
    command: String,
    arguments: Vec<String>,
    environment: BTreeMap<String, String>,
}

#[derive(Clone, PartialEq, Eq)]
enum McpServerConfig {
    Stdio(StdioServer),
    Http(HttpServer),
}
#[derive(Clone, PartialEq, Eq)]
struct HttpServer {
    url: String,
    headers: BTreeMap<String, zeroize::Zeroizing<String>>,
}
impl HttpServer {
    fn parse(server: &Value) -> Result<Self, McpConfigurationError> {
        use McpConfigurationError::{DuplicateName, InvalidParameters};
        let url = string_field(server, "url")?;
        if url.contains(['\0', '\r', '\n'])
            || !url::Url::parse(url).is_ok_and(|parsed| {
                matches!(parsed.scheme(), "http" | "https") && parsed.has_host()
            })
        {
            return Err(InvalidParameters);
        }
        let mut headers = BTreeMap::new();
        let mut names = std::collections::BTreeSet::new();
        for header in server
            .get("headers")
            .and_then(Value::as_array)
            .ok_or(InvalidParameters)?
        {
            let key = string_field(header, "name")?;
            let value = string_field(header, "value")?;
            if key.is_empty()
                || key.contains(['\r', '\n', '\0'])
                || value.contains(['\r', '\n', '\0'])
            {
                return Err(InvalidParameters);
            }
            if !names.insert(key.to_ascii_lowercase()) {
                return Err(DuplicateName);
            }
            headers.insert(key.to_owned(), zeroize::Zeroizing::new(value.to_owned()));
        }
        Ok(Self {
            url: url.to_owned(),
            headers,
        })
    }
}
impl McpServerConfig {
    fn native(&self) -> Value {
        match self {
            Self::Stdio(server) => {
                json!({"command":server.command,"args":server.arguments,"env":server.environment})
            }
            Self::Http(server) if server.headers.is_empty() => json!({"url":server.url}),
            Self::Http(server) => {
                let headers: BTreeMap<_, _> = server
                    .headers
                    .iter()
                    .map(|(key, value)| (key, value.as_str()))
                    .collect();
                json!({"url":server.url,"http_headers":headers})
            }
        }
    }
}
impl McpConfiguration {
    pub fn parse(
        catalog: &mut AcpSchemaCatalog,
        servers: &[Value],
    ) -> Result<Self, McpConfigurationError> {
        let mut parsed = BTreeMap::new();
        for server in servers {
            let schema = match server.get("type") {
                None => "McpServerStdio",
                Some(Value::String(kind)) if kind == "http" => "McpServerHttp",
                _ => return Err(McpConfigurationError::UnsupportedTransport),
            };
            if !catalog
                .validate(schema, server)
                .map_err(|_| McpConfigurationError::SchemaUnavailable)?
            {
                return Err(McpConfigurationError::InvalidParameters);
            }
            let name = string_field(server, "name")?;
            if name.is_empty() || name.contains('\0') {
                return Err(McpConfigurationError::InvalidParameters);
            }
            if schema == "McpServerHttp" {
                if parsed
                    .insert(
                        name.to_owned(),
                        McpServerConfig::Http(HttpServer::parse(server)?),
                    )
                    .is_some()
                {
                    return Err(McpConfigurationError::DuplicateName);
                }
                continue;
            }
            let command = string_field(server, "command")?;
            if !Path::new(command).is_absolute() || command.contains('\0') {
                return Err(McpConfigurationError::InvalidParameters);
            }
            let arguments = server
                .get("args")
                .and_then(Value::as_array)
                .ok_or(McpConfigurationError::InvalidParameters)?
                .iter()
                .map(|argument| {
                    argument
                        .as_str()
                        .filter(|value| !value.contains('\0'))
                        .map(str::to_owned)
                        .ok_or(McpConfigurationError::InvalidParameters)
                })
                .collect::<Result<Vec<_>, _>>()?;
            let mut environment = BTreeMap::new();
            for entry in server
                .get("env")
                .and_then(Value::as_array)
                .ok_or(McpConfigurationError::InvalidParameters)?
            {
                let key = string_field(entry, "name")?;
                let value = string_field(entry, "value")?;
                if key.is_empty() || key.contains(['=', '\0']) || value.contains('\0') {
                    return Err(McpConfigurationError::InvalidParameters);
                }
                if environment
                    .insert(key.to_owned(), value.to_owned())
                    .is_some()
                {
                    return Err(McpConfigurationError::DuplicateName);
                }
            }
            if parsed
                .insert(
                    name.to_owned(),
                    McpServerConfig::Stdio(StdioServer {
                        command: command.to_owned(),
                        arguments,
                        environment,
                    }),
                )
                .is_some()
            {
                return Err(McpConfigurationError::DuplicateName);
            }
        }
        Ok(Self { servers: parsed })
    }
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.servers.is_empty()
    }
    /// Insert into native thread/start's `config`; empty input leaves native preconfiguration
    /// alone. `settings` adds to a server of this configuration, or names one that the thread
    /// has from elsewhere.
    #[must_use]
    pub fn native_overrides(&self, settings: &serde_json::Map<String, Value>) -> Option<Value> {
        if self.is_empty() && settings.is_empty() {
            return None;
        }
        let mut servers = self
            .servers
            .iter()
            .map(|(name, server)| (name.clone(), server.native()))
            .collect::<serde_json::Map<_, _>>();
        for (name, added) in settings {
            match (servers.get_mut(name), added) {
                (Some(Value::Object(server)), Value::Object(added)) => {
                    server.extend(added.clone());
                }
                _ => {
                    servers.insert(name.clone(), added.clone());
                }
            }
        }
        Some(json!({"mcp_servers":servers}))
    }
}
fn string_field<'a>(value: &'a Value, field: &str) -> Result<&'a str, McpConfigurationError> {
    value
        .get(field)
        .and_then(Value::as_str)
        .ok_or(McpConfigurationError::InvalidParameters)
}
