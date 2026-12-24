//! Compile only profile entries owned by Switchboard, while the caller holds profile.lock.
use crate::{CodexAdapterError as Error, profile_config};
use std::{fs, io::ErrorKind, path::Path};
use switchboard_credential_custody::skill_projection::{
    link_if_present, sync_codex_skills, synced_workspaces, write_if_changed,
};

use profile_config::BUNDLED_MARKETPLACE;

pub(crate) fn sync_profile_files(
    router_root: &Path,
    user: &Path,
    profile: &Path,
) -> Result<(), Error> {
    let user = std::path::absolute(user)?;
    let profile = std::path::absolute(profile)?;
    ensure_profile_outputs(&profile)?;
    let config = profile_config::compiled_config(&user, &profile)?;
    let workspaces = synced_workspaces(router_root).map_err(|_| Error::WorkspaceSyncFailed)?;
    for entry in [
        "plugins/cache",
        BUNDLED_MARKETPLACE,
        "AGENTS.md",
        "prompts",
        "themes",
    ] {
        link_if_present(&user.join(entry), &profile.join(entry))?;
    }
    if let Some(hooks) = read_optional(&user.join("hooks.json"))? {
        write_if_changed(&profile.join("hooks.json"), &hooks, 0o644)?;
    }
    copy_rules(&user.join("rules"), &profile.join("rules"))?;
    write_if_changed(&profile.join("config.toml"), config.as_bytes(), 0o644)?;
    let skills = profile.join("skills");
    fs::create_dir_all(&skills)?;
    for workspace in workspaces {
        sync_codex_skills(&skills, &workspace).map_err(|_| Error::WorkspaceSyncFailed)?;
    }
    Ok(())
}

// User inputs may be links. The compiler must never publish into the user's
// tree through a redirected parent of one of its managed outputs.
fn ensure_profile_outputs(profile: &Path) -> Result<(), Error> {
    let root = profile.canonicalize()?;
    for parent in [
        "plugins",
        ".tmp",
        ".tmp/bundled-marketplaces",
        "rules",
        "skills",
        "skills/switchboard.managed",
    ] {
        let path = profile.join(parent);
        if path.try_exists()? && !path.canonicalize()?.starts_with(&root) {
            return Err(Error::InvalidProfileDirectory {
                reason: "compiler output outside the profile",
            });
        }
    }
    Ok(())
}

fn copy_rules(source: &Path, destination: &Path) -> Result<(), Error> {
    let entries = match fs::read_dir(source) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        if path
            .extension()
            .is_some_and(|extension| extension == "rules")
            && path.is_file()
        {
            let mut name = std::ffi::OsString::from("_switchboard-global-");
            name.push(entry.file_name());
            write_if_changed(&destination.join(name), &fs::read(&path)?, 0o644)?;
        }
    }
    Ok(())
}

fn read_optional(path: &Path) -> Result<Option<Vec<u8>>, Error> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}
