//! ACP settings hygiene and stale Router MCP cache pruning inside a managed profile.
use crate::{
    AntigravityAdapterError as Error, AntigravityHomeManager,
    profile_directory::{effective_uid, existing, open_directory},
};
use rustix::{
    fs::{Mode, OFlags, openat},
    io::Errno,
};
use serde_json::{Value, json};
use std::{
    ffi::OsStr,
    fs::{self, File},
    io::{ErrorKind, Read, Write},
    os::unix::fs::MetadataExt,
};
use switchboard_account_contracts::AccountProfile;

/// The one outbound rule the Router grants; other user rules are kept as they are.
pub const ACP_OUTBOUND_PERMISSION: &str = "read_url(*)";
const SETTINGS: &str = "settings.json";
const MCP_CACHE: &str = "mcp";
const MAX_SETTINGS_BYTES: u64 = 1 << 20;

fn invalid(reason: &'static str) -> Error {
    Error::InvalidProfileDirectory { reason }
}

/// `router-session_`, `router-coordination_` or `router-workspace_` plus an
/// eight-digit lowercase hexadecimal listener hash.
pub fn is_router_mcp_cache_name(name: &OsStr) -> bool {
    let Some((server_name, hash)) = name.to_str().and_then(|name| name.rsplit_once('_')) else {
        return false;
    };
    matches!(
        server_name,
        "router-session" | "router-coordination" | "router-workspace"
    ) && hash.len() == 8
        && hash
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn read_settings(directory: &File) -> Result<Value, Error> {
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
    let fd = match openat(directory, SETTINGS, flags, Mode::empty()) {
        Ok(fd) => fd,
        Err(Errno::NOENT) => return Ok(json!({})),
        Err(Errno::LOOP) => return Err(invalid("ACP settings must not be a link")),
        Err(errno) => return Err(std::io::Error::from(errno).into()),
    };
    let file = File::from(fd);
    let meta = file.metadata()?;
    if !meta.is_file()
        || meta.nlink() != 1
        || meta.uid() != effective_uid()
        || meta.len() > MAX_SETTINGS_BYTES
    {
        return Err(invalid("unsafe ACP settings file"));
    }
    let mut bytes = Vec::new();
    file.take(MAX_SETTINGS_BYTES + 1).read_to_end(&mut bytes)?;
    let settings: Value =
        serde_json::from_slice(&bytes).map_err(|_| invalid("ACP settings are not JSON"))?;
    if !settings.is_object() {
        return Err(invalid("ACP settings are not a JSON object"));
    }
    Ok(settings)
}

/// Add the outbound rule. `Ok(false)` when it is already granted.
fn grant_outbound(settings: &mut Value) -> Result<bool, Error> {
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
    if allow.contains(&outbound) {
        return Ok(false);
    }
    allow.push(outbound);
    Ok(true)
}

fn replace_settings(directory: &File, settings: &Value) -> Result<(), Error> {
    crate::atomic_file::write_atomically(directory, SETTINGS, |file| {
        serde_json::to_writer_pretty(&mut *file, settings).map_err(std::io::Error::from)?;
        file.write_all(b"\n")?;
        Ok(())
    })
}

impl AntigravityHomeManager {
    /// Grant `agy` outbound URL reads in this profile without replacing other user rules.
    /// Returns whether the settings changed.
    pub fn ensure_profile_acp_settings(&self, profile: &AccountProfile) -> Result<bool, Error> {
        let home = self.prepare_profile_home(profile)?;
        let directory = open_directory(&home.app_data_dir)?;
        let mut settings = read_settings(&directory)?;
        if !grant_outbound(&mut settings)? {
            return Ok(false);
        }
        replace_settings(&directory, &settings)?;
        Ok(true)
    }

    /// Discard MCP caches left by a previous Host listener before a managed `agy` starts.
    /// Only real directories with Router cache names inside this profile are removed.
    pub fn prune_stale_router_mcp_cache_dirs(
        &self,
        profile: &AccountProfile,
    ) -> Result<usize, Error> {
        let home = self.prepare_profile_home(profile)?;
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
