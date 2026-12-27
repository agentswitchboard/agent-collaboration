//! What a Codex thread is given besides its own servers when it is started.
use serde_json::{Map, Value};
use std::{io::ErrorKind, path::Path};
use switchboard_harness_baseline::RouterTools;

/// What a thread with the session set needs besides it, on a server with its configuration in
/// `codex_home`: the plain set of that configuration is off, and what the person set on it
/// holds for the session set. `has` tells which servers the thread is given. Nothing for a
/// configuration without the plain set, and for one that cannot be read: Codex says that itself.
pub(crate) async fn thread_server_settings(
    codex_home: &Path,
    has: impl Fn(&str) -> bool,
) -> Map<String, Value> {
    let file = codex_home.join("config.toml");
    let configuration = match tokio::fs::read_to_string(&file).await {
        Ok(text) => text.parse().ok(),
        Err(error) if error.kind() == ErrorKind::NotFound => Some(toml::Table::new()),
        Err(_) => None,
    };
    let Some(configuration) = configuration else {
        tracing::warn!(
            file = %file.display(),
            "Codex's settings cannot be read, so a thread can have the Router's tools twice"
        );
        return Map::new();
    };
    let mut settings = switchboard_harness_baseline::codex_thread_servers(&configuration);
    for tools in RouterTools::ALL {
        if !has(tools.session_server()) {
            settings.remove(tools.session_server());
            settings.remove(tools.plain_server());
        }
    }
    settings
}
