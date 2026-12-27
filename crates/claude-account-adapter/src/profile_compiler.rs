//! Personal files shared by Claude profiles. Workspace plugins attach to sessions.
use crate::ClaudeAdapterError as Error;
use serde_json::{Map, Value};
use std::{fs, io::ErrorKind, path::Path};
use switchboard_harness_baseline::{
    RouterEndpoints, allow_in_claude, drop_router_servers, restrict_session_servers_in_claude,
};
use switchboard_workspace_extensions::skill_projection::{link_if_present, write_if_changed};

type JsonObject = Map<String, Value>;

fn malformed(reason: &'static str) -> Error {
    Error::InvalidProfileDirectory { reason }
}

fn read_object(path: &Path) -> Result<Option<JsonObject>, Error> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|_| malformed("Claude configuration must be a JSON object"))
}

fn publish_object(path: &Path, object: &JsonObject) -> Result<(), Error> {
    let mut bytes = serde_json::to_vec_pretty(object)
        .map_err(|_| malformed("cannot encode Claude configuration"))?;
    bytes.push(b'\n');
    write_if_changed(path, &bytes, 0o644)?;
    Ok(())
}

fn sync_settings(user: &Path, config: &Path) -> Result<(), Error> {
    let path = config.join("settings.json");
    // Without the person's file the profile keeps the settings it had.
    let mut settings = match read_object(&user.join("settings.json"))? {
        Some(settings) => settings,
        None => read_object(&path)?.unwrap_or_default(),
    };
    strip_auth_overrides(&mut settings)?;
    if let Err(error) = allow_in_claude(&mut settings) {
        tracing::warn!(%error, "Claude asks before it uses the Router's tools in this profile");
    }
    restrict_session_servers_in_claude(&mut settings);
    publish_object(&path, &settings)
}

fn strip_auth_overrides(settings: &mut JsonObject) -> Result<(), Error> {
    settings.remove("apiKeyHelper");
    if let Some(env) = settings.get_mut("env") {
        let env = env
            .as_object_mut()
            .ok_or_else(|| malformed("Claude settings env must be an object"))?;
        for key in [
            "ANTHROPIC_API_KEY",
            "ANTHROPIC_AUTH_TOKEN",
            "ANTHROPIC_BASE_URL",
            "ANTHROPIC_CUSTOM_HEADERS",
        ] {
            env.remove(key);
        }
    }
    Ok(())
}

/// Import only per-project trust decisions. A local decision, including false,
/// takes precedence over the one in the user's default home.
fn merge_trust(local: &mut JsonObject, projects: &Value) -> Result<(), Error> {
    let shape = || malformed("invalid Claude project trust settings");
    for (path, project) in projects.as_object().ok_or_else(shape)? {
        let Some(value) = project.get("hasTrustDialogAccepted") else {
            continue;
        };
        let accepted = value.as_bool().ok_or_else(shape)?;
        local
            .entry("projects")
            .or_insert_with(|| Value::Object(Map::new()))
            .as_object_mut()
            .ok_or_else(shape)?
            .entry(path.clone())
            .or_insert_with(|| Value::Object(Map::new()))
            .as_object_mut()
            .ok_or_else(shape)?
            .entry("hasTrustDialogAccepted")
            .or_insert(Value::Bool(accepted));
    }
    Ok(())
}

fn sync_account_config(
    user: &Path,
    config: &Path,
    router: Option<&RouterEndpoints>,
) -> Result<(), Error> {
    let source_path = user.with_file_name(".claude.json");
    let source = read_object(&source_path)?;
    let path = config.join(".claude.json");
    // A link back to the default account file carries the user's login. Seed
    // only the shared fields and replace that link at the profile entry.
    let shared_file = source.is_some()
        && path.is_symlink()
        && fs::canonicalize(&path)? == fs::canonicalize(&source_path)?;
    let previous = if shared_file {
        Map::new()
    } else {
        read_object(&path)?.unwrap_or_default()
    };
    let mut local = previous.clone();
    let mut source = source.unwrap_or_default();
    // Start from the profile, so identity, onboarding and caches never cross homes.
    if let Some(servers) = source.remove("mcpServers") {
        let Value::Object(servers) = servers else {
            return Err(malformed("Claude mcpServers must be an object"));
        };
        // Replace each shared server as a unit so stale arguments or environment
        // values cannot survive a change. Other profile server names remain local.
        local
            .entry("mcpServers")
            .or_insert_with(|| Value::Object(Map::new()))
            .as_object_mut()
            .ok_or_else(|| malformed("profile mcpServers must be an object"))?
            .extend(servers);
    }
    if let Some(projects) = source.get("projects") {
        merge_trust(&mut local, projects)?;
    }
    if let Some(servers) = local.get_mut("mcpServers").and_then(Value::as_object_mut) {
        drop_router_servers(servers, router);
    }
    if shared_file || local != previous {
        publish_object(&path, &local)?;
    }
    Ok(())
}

pub(crate) fn sync_personal_files(
    user: &Path,
    config: &Path,
    router: Option<&RouterEndpoints>,
) -> Result<(), Error> {
    sync_account_config(user, config, router)?;
    sync_settings(user, config)?;
    for name in ["CLAUDE.md", "agents", "commands", "hooks"] {
        let source = user.join(name);
        if name != "hooks" || source.is_dir() {
            link_if_present(&source, &config.join(name))?;
        }
    }
    let skills = config.join("skills");
    fs::create_dir_all(&skills)?;
    fs::create_dir_all(config.join("plugins"))?;
    // A pre-existing link already presents its own contents. Writing children
    // through it could mutate a user's shared skills directory.
    if skills.is_symlink() {
        return Ok(());
    }
    let entries = match fs::read_dir(user.join("skills")) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    for entry in entries {
        let entry = entry?;
        if entry.file_name() != "synced" {
            link_if_present(&entry.path(), &skills.join(entry.file_name()))?;
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "profile_compiler_test.rs"]
mod tests;
