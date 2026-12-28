//! The Router's tool servers for a thread of its own. Codex keeps none of them with the
//! thread, so they are given each time Codex loads it, not only when the thread is new.
use crate::{AcpSchemaCatalog, McpConfiguration, McpConfigurationError};
use serde_json::{Map, Value};

/// Intentionally lacks Debug, as `McpConfiguration` does.
#[derive(Clone)]
pub struct RouterThreadServers {
    /// The servers, as ACP describes a stdio server.
    pub servers: Vec<Value>,
    /// More about them than ACP can say, by name, in Codex's own form.
    pub settings: Map<String, Value>,
}

impl RouterThreadServers {
    /// The part of `config` with which Codex gives a thread these servers.
    pub fn native_config(
        &self,
        catalog: &mut AcpSchemaCatalog,
    ) -> Result<Map<String, Value>, McpConfigurationError> {
        let configuration = McpConfiguration::parse(catalog, &self.servers)?;
        Ok(match configuration.native_overrides(&self.settings) {
            Some(Value::Object(config)) => config,
            _ => Map::new(),
        })
    }
}
