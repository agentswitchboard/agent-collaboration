//! Compile only profile entries owned by Switchboard, while the caller holds profile.lock.
use crate::{CodexAdapterError as Error, profile_config};
use std::{fs, io::ErrorKind, path::Path};
use switchboard_harness_baseline::{CODEX_RULES_FILE, RouterEndpoints, codex_rules};
use switchboard_workspace_extensions::skill_projection::{
    WorkspaceResults, link_if_present, project_workspaces, sync_codex_skills, write_if_changed,
};

use profile_config::BUNDLED_MARKETPLACE;

/// Codex has no setting for one more skill folder, but it follows a linked one. It knows a
/// skill by its real path, so the person's skills are the same ones as in the default home,
/// also for their on and off settings. It skips hidden folders: `.system`, the bundled
/// skills, comes only from the profile, where Codex installs it.
const PERSONAL_SKILLS: &str = "skills/switchboard.default-home";

pub(crate) fn sync_profile_files(
    router_root: &Path,
    user: &Path,
    profile: &Path,
    router: Option<&RouterEndpoints>,
) -> Result<WorkspaceResults, Error> {
    let user = std::path::absolute(user)?;
    let profile = std::path::absolute(profile)?;
    ensure_profile_outputs(&profile)?;
    let (config, marketplaces) = profile_config::compiled_config(&user, &profile, router)?;
    sync_marketplace_links(&user, &profile, &marketplaces)?;
    for entry in [BUNDLED_MARKETPLACE, "AGENTS.md", "prompts", "themes"] {
        link_if_present(&user.join(entry), &profile.join(entry))?;
    }
    if let Some(hooks) = read_optional(&user.join("hooks.json"))? {
        write_if_changed(&profile.join("hooks.json"), &hooks, 0o644)?;
    }
    copy_rules(&user.join("rules"), &profile.join("rules"))?;
    write_if_changed(
        &profile.join("rules").join(CODEX_RULES_FILE),
        codex_rules().as_bytes(),
        0o644,
    )?;
    write_if_changed(&profile.join("config.toml"), config.as_bytes(), 0o644)?;
    let skills = profile.join("skills");
    fs::create_dir_all(&skills)?;
    link_if_present(&user.join("skills"), &profile.join(PERSONAL_SKILLS))?;
    project_workspaces(router_root, |workspace| {
        sync_codex_skills(&skills, &workspace)
    })
    .map_err(|_| Error::WorkspaceSyncFailed)
}

// User inputs may be links. The compiler must never publish into the user's
// tree through a redirected parent of one of its managed outputs.
fn ensure_profile_outputs(profile: &Path) -> Result<(), Error> {
    let root = profile.canonicalize()?;
    for parent in [
        "plugins",
        "plugins/cache",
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

fn sync_marketplace_links(user: &Path, profile: &Path, names: &[String]) -> Result<(), Error> {
    let source = user.join("plugins/cache");
    let cache = profile.join("plugins/cache");
    fs::create_dir_all(&cache)?;
    if !cache.symlink_metadata()?.is_dir() {
        return Err(Error::InvalidProfileDirectory {
            reason: "redirected plugin cache",
        });
    }
    for entry in fs::read_dir(&cache)? {
        let entry = entry?;
        if entry.file_type()?.is_symlink()
            && !names.iter().any(|name| entry.file_name() == name.as_str())
            && fs::read_link(entry.path())?.starts_with(&source)
        {
            fs::remove_file(entry.path())?;
        }
    }
    for name in names {
        let destination = cache.join(name);
        if !destination
            .symlink_metadata()
            .is_ok_and(|meta| meta.is_dir())
        {
            link_if_present(&source.join(name), &destination)?;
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
            // The profile has its own.
            && entry.file_name() != CODEX_RULES_FILE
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
