//! What stands in the person's settings of ours.

use crate::personal_settings::PersonalSettings;
use serde::Serialize;
use serde_json::Value;
use std::path::PathBuf;

use std::io::ErrorKind;
use switchboard_harness_baseline::{RouterTools, is_router_address_of_this_mac, json_server_url};

#[derive(Serialize)]
pub struct SetupReport {
    pub path: PathBuf,
    pub status: &'static str,
    pub changes: Vec<String>,
    pub conflicts: Vec<String>,
}

/// The plain servers of the Router that Claude finds in this home. A session with a set of its
/// own switches them off. A server that the person has under our name is none of them.
#[must_use]
pub fn plain_claude_servers(settings: &PersonalSettings) -> Vec<String> {
    let path = settings.claude_servers();
    let found: Value = match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            // The words of the error can repeat a value of the file, so only its place is told.
            tracing::warn!(
                file = %path.display(),
                line = error.line(),
                "Claude's settings cannot be read, so a session can have the Router's tools twice"
            );
            Value::Null
        }),
        Err(error) if error.kind() == ErrorKind::NotFound => Value::Null,
        Err(error) => {
            tracing::warn!(
                file = %path.display(),
                %error,
                "Claude's settings cannot be read, so a session can have the Router's tools twice"
            );
            Value::Null
        }
    };
    let Some(servers) = found.get("mcpServers") else {
        return Vec::new();
    };
    RouterTools::ALL
        .into_iter()
        .map(RouterTools::plain_server)
        .filter(|name| {
            servers
                .get(name)
                .and_then(json_server_url)
                .is_some_and(is_router_address_of_this_mac)
        })
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
#[path = "setup_report_test.rs"]
mod tests;
