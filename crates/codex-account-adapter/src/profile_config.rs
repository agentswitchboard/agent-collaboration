//! Rebase the user's Codex configuration for an isolated app-server.
use crate::CodexAdapterError as Error;
use std::{fs, io::ErrorKind, path::Path};
use switchboard_harness_baseline::{RouterEndpoints, place_plain_codex_servers};
use toml::{Table, Value};

pub(crate) const BUNDLED_MARKETPLACE: &str = ".tmp/bundled-marketplaces/openai-bundled";

pub(crate) fn compiled_config(
    user: &Path,
    profile: &Path,
    router: Option<&RouterEndpoints>,
) -> Result<(String, Vec<String>), Error> {
    let mut config = read_config(profile)?;
    let mut personal = read_config(user)?;
    rekey_hooks(&mut personal, user, profile)?;

    // MCP is a mirror. A server removed by the owner must not stay active here.
    let earlier_servers = config.remove("mcp_servers");
    config.remove("marketplaces");
    merge_settings(&mut config, personal)?;
    place_plain_codex_servers(
        &mut config,
        earlier_servers.as_ref().and_then(Value::as_table),
        router,
    );
    isolate_settings(&mut config);
    if let Some(profiles) = config.get_mut("profiles").and_then(Value::as_table_mut) {
        for settings in profiles
            .iter_mut()
            .filter_map(|(_, value)| value.as_table_mut())
        {
            isolate_settings(settings);
            rebase_inputs(settings, user)?;
        }
    }
    rebase_inputs(&mut config, user)?;
    if let Some(markets) = config.get_mut("marketplaces").and_then(Value::as_table_mut) {
        rebase_marketplaces(markets, user, profile, Path::is_dir)?;
    }
    config.insert(
        "cli_auth_credentials_store".into(),
        Value::String("file".into()),
    );
    let names = config
        .get("marketplaces")
        .and_then(Value::as_table)
        .map(|table| table.keys().cloned().collect())
        .unwrap_or_default();
    Ok((
        toml::to_string(&config).map_err(|_| Error::InvalidConfig)?,
        names,
    ))
}

fn rebase_marketplaces(
    markets: &mut Table,
    user: &Path,
    profile: &Path,
    is_dir: impl Fn(&Path) -> bool,
) -> Result<(), Error> {
    let clones = user.join(".tmp/marketplaces");
    for (name, entry) in markets {
        if matches!(name.as_str(), "openai-curated" | "openai-api-curated")
            || Path::new(name).file_name() != Some(name.as_ref())
            || name.contains(['/', '\\', '\0'])
        {
            return Err(Error::InvalidConfig);
        }
        let path = if name == "openai-bundled" {
            profile.join(BUNDLED_MARKETPLACE)
        } else {
            let clone = clones.join(name);
            if !is_dir(&clone) {
                continue;
            }
            clone
        };
        let market = entry.as_table_mut().ok_or(Error::InvalidConfig)?;
        market.insert("source_type".into(), Value::String("local".into()));
        market.insert("source".into(), path_value(&path)?);
    }
    Ok(())
}

fn read_config(home: &Path) -> Result<Table, Error> {
    match fs::read_to_string(home.join("config.toml")) {
        Ok(text) => text.parse().map_err(|_| Error::InvalidConfig),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(Table::new()),
        Err(error) => Err(error.into()),
    }
}

fn merge_settings(profile: &mut Table, mut user: Table) -> Result<(), Error> {
    // Trust decisions made inside this profile take priority over imported defaults.
    if let Some(projects) = profile.get("projects").and_then(Value::as_table)
        && let Some(imported) = user.get_mut("projects").and_then(Value::as_table_mut)
    {
        imported.extend(projects.clone());
    }
    if let Some(hooks) = profile.get_mut("hooks").and_then(Value::as_table_mut)
        && let Some(imported) = user.remove("hooks")
    {
        let Value::Table(mut entries) = imported else {
            return Err(Error::InvalidConfig);
        };
        if let Some(state) = entries.remove("state") {
            let Value::Table(state) = state else {
                return Err(Error::InvalidConfig);
            };
            let approvals = hooks
                .entry("state")
                .or_insert_with(|| Value::Table(Table::new()))
                .as_table_mut()
                .ok_or(Error::InvalidConfig)?;
            for (key, value) in state {
                approvals.entry(key).or_insert(value);
            }
        }
        hooks.extend(entries);
    }
    profile.extend(user);
    Ok(())
}

fn rekey_hooks(config: &mut Table, user: &Path, profile: &Path) -> Result<(), Error> {
    let Some(hooks) = config.get_mut("hooks").and_then(Value::as_table_mut) else {
        return Ok(());
    };
    let Some(entries) = hooks.get_mut("state") else {
        return Ok(());
    };
    let state = entries.as_table_mut().ok_or(Error::InvalidConfig)?;
    let prefix = format!("{}/", user.display());
    for (key, value) in std::mem::take(state) {
        let key = match key.strip_prefix(&prefix) {
            Some(suffix) => format!("{}/{suffix}", profile.display()),
            None => key,
        };
        state.insert(key, value);
    }
    Ok(())
}

fn isolate_settings(config: &mut Table) {
    for key in [
        "openai_base_url",
        "chatgpt_base_url",
        "base_url",
        "model_provider",
        "model_providers",
        "sqlite_home",
        "log_dir",
        "cli_auth_credentials_store",
    ] {
        config.remove(key);
    }
}

fn path_value(path: &Path) -> Result<Value, Error> {
    Ok(Value::String(
        path.to_str().ok_or(Error::InvalidConfig)?.to_owned(),
    ))
}

fn rebase_input(entry: &mut Table, key: &str, user: &Path) -> Result<(), Error> {
    if let Some(value) = entry.get_mut(key) {
        let path = Path::new(value.as_str().ok_or(Error::InvalidConfig)?);
        if path.is_relative() {
            *value = path_value(&user.join(path))?;
        }
    }
    Ok(())
}

fn rebase_inputs(config: &mut Table, user: &Path) -> Result<(), Error> {
    rebase_input(config, "model_instructions_file", user)?;
    if let Some(agents) = config.get_mut("agents").and_then(Value::as_table_mut) {
        for settings in agents
            .iter_mut()
            .filter_map(|(_, value)| value.as_table_mut())
        {
            rebase_input(settings, "config_file", user)?;
        }
    }
    if let Some(skills) = config
        .get_mut("skills")
        .and_then(|skills| skills.get_mut("config"))
        .and_then(Value::as_array_mut)
    {
        for settings in skills.iter_mut().filter_map(Value::as_table_mut) {
            rebase_input(settings, "path", user)?;
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "profile_config_test.rs"]
mod tests;
