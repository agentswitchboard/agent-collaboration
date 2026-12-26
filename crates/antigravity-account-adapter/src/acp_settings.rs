//! ACP settings hygiene and stale Router MCP cache pruning inside a managed profile.
use crate::{
    AntigravityAdapterError as Error, AntigravityHomeManager,
    profile_directory::{effective_uid, existing, open_directory},
};
use serde_json::{Value, json};
use std::{
    ffi::OsStr,
    fs::{self, File},
    io::{ErrorKind, Write},
    os::unix::fs::MetadataExt,
    path::Path,
};
use switchboard_account_contracts::AccountProfile;

/// The one outbound rule the Router grants; other user rules are kept as they are.
pub const ACP_OUTBOUND_PERMISSION: &str = "read_url(*)";
const SETTINGS: &str = "settings.json";
const MCP_CACHE: &str = "mcp";

fn invalid(reason: &'static str) -> Error {
    Error::InvalidProfileDirectory { reason }
}

/// The name of one of the Router's MCP servers and `_`, plus an eight-digit lowercase
/// hexadecimal listener hash.
pub fn is_router_mcp_cache_name(name: &OsStr) -> bool {
    let Some((server_name, hash)) = name.to_str().and_then(|name| name.rsplit_once('_')) else {
        return false;
    };
    matches!(
        server_name,
        "router-session" | "router-coordination" | "router-workspace" | "agent-router-connectors"
    ) && hash.len() == 8
        && hash
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

enum ConfigFile {
    Missing,
    /// `agy` itself leaves an empty `mcp_config.json` where there was none.
    Empty,
    Object(Value),
}

impl ConfigFile {
    fn content(self) -> Option<Value> {
        match self {
            Self::Missing => None,
            Self::Empty => Some(json!({})),
            Self::Object(value) => Some(value),
        }
    }
}

fn read_config(path: &Path) -> Result<ConfigFile, Error> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(ConfigFile::Missing),
        Err(error) => return Err(error.into()),
    };
    if bytes.trim_ascii().is_empty() {
        return Ok(ConfigFile::Empty);
    }
    let value: Value =
        serde_json::from_slice(&bytes).map_err(|_| invalid("invalid Gemini JSON configuration"))?;
    if !value.is_object() {
        return Err(invalid("Gemini configuration must be a JSON object"));
    }
    Ok(ConfigFile::Object(value))
}

fn grant_outbound(settings: &mut Value) -> Result<(), Error> {
    let shape = || invalid("ACP settings permissions have an unexpected shape");
    let allow = settings
        .as_object_mut()
        .ok_or_else(shape)?
        .entry("permissions")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(shape)?
        .entry("allow")
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .ok_or_else(shape)?;
    let outbound = Value::String(ACP_OUTBOUND_PERMISSION.to_owned());
    if !allow.contains(&outbound) {
        allow.push(outbound);
    }
    Ok(())
}

/// The user file is authoritative on each sync. If settings disappear or are empty, retain
/// the last profile permissions so missing input cannot erase a deny rule.
pub(crate) fn refresh_config(user: &Path, profile: &Path, name: &str) -> Result<(), Error> {
    let source = match read_config(&user.join(name))? {
        ConfigFile::Empty if name == SETTINGS => None,
        file @ (ConfigFile::Missing | ConfigFile::Empty | ConfigFile::Object(_)) => file.content(),
    };
    let path = profile.join(name);
    let on_disk = read_config(&path)?;
    let rewrite = matches!(on_disk, ConfigFile::Empty) || path.is_symlink();
    let current = on_disk.content();
    let mut refreshed = match source {
        Some(value) => value,
        None if name == SETTINGS => current.clone().unwrap_or_else(|| json!({})),
        None => {
            // Removing an optional mirror must also retire its hooks or servers.
            match fs::remove_file(path) {
                Ok(()) => {}
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
            return Ok(());
        }
    };
    if name == SETTINGS {
        grant_outbound(&mut refreshed)?;
    }
    if current.as_ref() == Some(&refreshed) && !rewrite {
        return Ok(());
    }
    crate::atomic_file::write_atomically(&File::open(profile)?, name, |file| {
        serde_json::to_writer_pretty(&mut *file, &refreshed).map_err(std::io::Error::from)?;
        file.write_all(b"\n")?;
        Ok(())
    })
}

impl AntigravityHomeManager {
    /// Discard MCP caches left by a previous Host listener before a managed `agy` starts.
    /// Only real directories with Router cache names inside this profile are removed.
    pub fn prune_stale_router_mcp_cache_dirs(
        &self,
        profile: &AccountProfile,
    ) -> Result<usize, Error> {
        let home = self.prepare_chain(profile)?;
        let mcp = home.app_data_dir.join(MCP_CACHE);
        if existing(&mcp)?.is_none() {
            return Ok(0);
        }
        let meta = open_directory(&mcp)?.metadata()?;
        if meta.uid() != effective_uid() {
            return Err(invalid("MCP cache directory is not owned by this user"));
        }
        let mut pruned = 0;
        for entry in fs::read_dir(&mcp)? {
            let entry = entry?;
            if !is_router_mcp_cache_name(&entry.file_name()) {
                continue;
            }
            let path = entry.path();
            let removed = match fs::symlink_metadata(&path) {
                Ok(meta) if meta.is_dir() => fs::remove_dir_all(&path).map(|()| true),
                Ok(_) => Ok(false),
                Err(error) => Err(error),
            };
            match removed {
                Ok(true) => pruned += 1,
                Ok(false) => {}
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
        Ok(pruned)
    }
}

#[cfg(test)]
#[path = "acp_settings_test.rs"]
mod tests;
