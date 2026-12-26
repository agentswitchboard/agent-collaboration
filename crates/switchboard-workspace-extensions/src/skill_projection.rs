//! Persist verified workspace bundles separately from profiles. Only an
//! explicit sync changes the local revision that a launch can observe.
mod directories;
mod tree;
mod workspace_store;

pub use directories::{
    SkillRootError, check_skill_root_location, link_if_present, write_if_changed,
};
use std::{
    fs::{self, File},
    path::Path,
};
use switchboard_account_contracts::{
    ProjectionReport, ProjectionState, SkillBundleValidationError, WorkspaceSkillBundle,
    WorkspaceSkillSpec, canonical_skill_bundle_bytes, validate_compiled_skills,
};
pub(crate) use tree::move_directory_into_place;
pub use workspace_store::{
    ProfileSync, SyncedWorkspace, WorkspaceResults, project_workspaces, sync_workspace_bundle,
    synced_workspaces, verified_workspaces, workspace_plugin_paths,
};

const MANAGED: &str = "switchboard.managed";

#[derive(Debug, thiserror::Error)]
pub enum SkillProjectionError {
    #[error(transparent)]
    InvalidBundle(#[from] SkillBundleValidationError),
    #[error("skill bundle digest mismatch")]
    DigestMismatch,
    #[error("workspace revision conflicts with the local bundle")]
    RevisionConflict,
    #[error("invalid local workspace plugin manifest")]
    Manifest,
    #[error(transparent)]
    Root(#[from] SkillRootError),
    #[error("invalid workspace skill tree")]
    UnsafeTree,
    #[error("skill projection I/O failed")]
    Io(#[from] std::io::Error),
}
use SkillProjectionError as Error;

impl From<rustix::io::Errno> for Error {
    fn from(value: rustix::io::Errno) -> Self {
        Self::Io(value.into())
    }
}

pub fn workspace_skill_bundle_digest(skills: &[WorkspaceSkillSpec]) -> Result<String, Error> {
    let bytes = canonical_skill_bundle_bytes(skills)?;
    Ok(
        aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA512, &bytes)
            .as_ref()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect(),
    )
}

pub fn valid_skill_digest(value: &str) -> bool {
    value.len() == 128
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

pub fn verify_workspace_skill_bundle(bundle: &WorkspaceSkillBundle) -> Result<(), Error> {
    if workspace_skill_bundle_digest(&bundle.skills)? != bundle.expected_digest {
        return Err(Error::DigestMismatch);
    }
    Ok(())
}

fn projected(bundle: &WorkspaceSkillBundle) -> ProjectionReport {
    ProjectionReport {
        state: ProjectionState::Projected,
        revision: bundle.revision,
        observed_digest: Some(bundle.expected_digest.clone()),
    }
}

fn write_namespace(
    destination: &Path,
    bundle: &WorkspaceSkillBundle,
) -> Result<ProjectionReport, Error> {
    if !tree::matches_tree(destination, &bundle.skills) {
        tree::replace_directory(destination, |dir| tree::write_skills(dir, &bundle.skills))?;
    }
    Ok(projected(bundle))
}

/// The caller holds the profile lock. A workspace owns only its UUID directory.
pub fn sync_codex_skills(
    root: &Path,
    workspace: &SyncedWorkspace,
) -> Result<ProjectionReport, Error> {
    verify_workspace_skill_bundle(&workspace.bundle)?;
    validate_compiled_skills(&workspace.bundle.skills)?;
    let path = root.join(MANAGED).join(workspace.workspace_id.as_str());
    let report = write_namespace(&path, &workspace.bundle)?;
    if !tree::matches_tree(&path, &workspace.bundle.skills) {
        return Err(Error::DigestMismatch);
    }
    Ok(report)
}

/// Antigravity reads flat skill directories. The caller rewrites the discovery
/// name in each entry document before publishing under the profile lock.
pub fn sync_flat_skills(
    root: &Path,
    workspace: &SyncedWorkspace,
) -> Result<ProjectionReport, Error> {
    let workspace_id = &workspace.workspace_id;
    let skills = &workspace.bundle.skills;
    validate_compiled_skills(skills)?;
    fs::create_dir_all(root)?;
    let prefix = format!("switchboard-{workspace_id}-");
    let mut keep = std::collections::BTreeSet::new();
    for skill in skills {
        let name = format!("{prefix}{}", skill.name);
        let path = root.join(&name);
        if !tree::matches_skill(&path, skill) {
            tree::replace_directory(&path, |dir| tree::write_skill(dir, skill))?;
        }
        if !tree::matches_skill(&path, skill) {
            return Err(Error::DigestMismatch);
        }
        keep.insert(name);
    }
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let Some(name) = entry.file_name().into_string().ok() else {
            continue;
        };
        if name.starts_with(&prefix) && !keep.contains(&name) && entry.file_type()?.is_dir() {
            fs::remove_dir_all(entry.path())?;
        }
    }
    Ok(projected(&workspace.bundle))
}

pub fn inspect_workspace_skill_projection(
    skills_root: &Path,
    revision: u64,
    expected_digest: &str,
) -> Result<ProjectionReport, Error> {
    let root = File::open(skills_root)?;
    root.lock_shared()?;
    let managed = skills_root.join(MANAGED);
    if !managed.try_exists()? {
        return Ok(ProjectionReport {
            state: ProjectionState::Unprojected,
            revision,
            observed_digest: None,
        });
    }
    let observed_digest = match tree::read_skills(&managed)
        .and_then(|skills| workspace_skill_bundle_digest(&skills))
    {
        Ok(digest) => Some(digest),
        Err(Error::UnsafeTree | Error::InvalidBundle(_)) => None,
        Err(error) => return Err(error),
    };
    let state = if observed_digest.as_deref() == Some(expected_digest) {
        ProjectionState::Projected
    } else {
        ProjectionState::DriftDetected
    };
    Ok(ProjectionReport {
        state,
        revision,
        observed_digest,
    })
}

pub fn apply_to_profile<E>(
    root: &Path,
    bundle: &WorkspaceSkillBundle,
    prepare: impl FnOnce() -> Result<(), E>,
) -> Result<ProjectionReport, Error> {
    verify_workspace_skill_bundle(bundle)?;
    check_skill_root_location(root)?;
    if !root.try_exists()? {
        prepare().map_err(|_| Error::UnsafeTree)?;
    }
    publish_verified_bundle(root, bundle)
}

/// The deferred adapters have a single managed directory.
pub fn apply_workspace_skill_bundle(
    skills_root: &Path,
    bundle: &WorkspaceSkillBundle,
) -> Result<ProjectionReport, Error> {
    verify_workspace_skill_bundle(bundle)?;
    publish_verified_bundle(skills_root, bundle)
}

fn publish_verified_bundle(
    skills_root: &Path,
    bundle: &WorkspaceSkillBundle,
) -> Result<ProjectionReport, Error> {
    let directory = File::open(skills_root)?;
    directory.lock()?;
    write_namespace(&skills_root.join(MANAGED), bundle)
}

#[cfg(test)]
#[path = "skill_projection_test.rs"]
mod tests;
