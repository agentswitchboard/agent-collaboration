//! Refresh the profile from local user configuration and the machine's synced workspaces.
use crate::{
    AntigravityAdapterError as Error, AntigravityHomeManager, AntigravityProfileHome,
    acp_settings::refresh_config, skill_frontmatter::rewrite_skill_names,
};
use std::{
    fs,
    path::{Path, PathBuf},
};
use switchboard_account_contracts::AccountProfile;
use switchboard_workspace_extensions::skill_projection::{
    ProfileSync, link_if_present, project_workspaces, sync_flat_skills, write_if_changed,
};

/// Links to user inputs belong inside the profile's own output directories.
/// Following an alias here could write settings or workspace skills into the user's home.
fn output_directory(parent: &Path, name: &str) -> Result<PathBuf, Error> {
    let path = parent.join(name);
    fs::create_dir_all(&path)?;
    if path.canonicalize()? != parent.canonicalize()?.join(name) {
        return Err(Error::InvalidProfileDirectory {
            reason: "compiler output points outside its profile location",
        });
    }
    Ok(path)
}

fn link_personal_skills(user: &Path, destination: &Path) -> Result<(), Error> {
    let shared = user.join(".agents/skills");
    if shared.try_exists()? {
        for entry in fs::read_dir(&shared)? {
            let entry = entry?;
            link_if_present(&entry.path(), &destination.join(entry.file_name()))?;
        }
    }
    // A removed user skill leaves its per-entry link dangling. Only links
    // pointing at that exact source are ours, never an unrelated manual link.
    for entry in fs::read_dir(destination)? {
        let entry = entry?;
        if entry.file_type()?.is_symlink() {
            let source = shared.join(entry.file_name());
            if fs::read_link(entry.path())? == source && !source.try_exists()? {
                fs::remove_file(entry.path())?;
            }
        }
    }
    Ok(())
}

impl AntigravityHomeManager {
    /// The CLI and automatic launch both compile under the same per-profile lock.
    /// No config, link or workspace entry is changed before acquiring it.
    pub fn sync_profile(
        &self,
        profile: &AccountProfile,
    ) -> Result<ProfileSync<AntigravityProfileHome>, Error> {
        let _guard = self.acquire_lock(profile)?;
        let home = self.home_paths(profile)?;
        home.ensure_probe_links()?;
        let config = output_directory(&home.gemini_dir, "config")?;
        let skills = output_directory(&home.app_data_dir, "skills")?;
        let user_config = self.default_gemini_dir.join("config");
        let marker = config.join(".migrated");
        if !marker.is_file() {
            write_if_changed(&marker, b"", 0o644)?;
        }
        for file in ["hooks.json", "mcp_config.json"] {
            refresh_config(&user_config, &config, file, self.router.as_ref())?;
        }
        refresh_config(
            &self.default_gemini_dir.join("antigravity-cli"),
            &home.app_data_dir,
            "settings.json",
            self.router.as_ref(),
        )?;
        for path in ["config/plugins", "config/skills", "GEMINI.md"] {
            link_if_present(
                &self.default_gemini_dir.join(path),
                &home.gemini_dir.join(path),
            )?;
        }
        if let Some(user_home) = self.default_gemini_dir.parent() {
            link_personal_skills(user_home, &skills)?;
        }
        let workspaces = project_workspaces(&self.router_root, |mut workspace| {
            rewrite_skill_names(&workspace.workspace_id, &mut workspace.bundle.skills);
            sync_flat_skills(&skills, &workspace)
        })?;
        Ok(ProfileSync { home, workspaces })
    }

    pub fn prepare_profile_home(
        &self,
        profile: &AccountProfile,
    ) -> Result<AntigravityProfileHome, Error> {
        Ok(self.sync_profile(profile)?.home)
    }

    pub fn profile_skill_read_only_roots(
        &self,
        profile: &AccountProfile,
    ) -> Result<Vec<PathBuf>, Error> {
        Ok(self.prepare_profile_home(profile)?.skill_roots)
    }
}
