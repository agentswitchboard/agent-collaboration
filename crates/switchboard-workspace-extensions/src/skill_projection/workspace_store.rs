use super::{
    SkillProjectionError as Error, projected, tree, verify_workspace_skill_bundle, write_if_changed,
};
use std::{
    fs::{self, File},
    path::{Path, PathBuf},
};
use switchboard_account_contracts::{
    ProjectionReport, WorkspacePluginManifest, WorkspaceSkillBundle,
};
use workspace_ids::WorkspaceId;

const STORE: &str = "workspace-plugins";
const MANIFEST: &str = "manifest.json";
const PLUGIN: &str = ".claude-plugin/plugin.json";

pub struct SyncedWorkspace {
    pub workspace_id: WorkspaceId,
    pub bundle: WorkspaceSkillBundle,
    pub plugin_path: PathBuf,
}

fn descriptor(revision: u64) -> String {
    format!(r#"{{"name":"switchboard","version":"0.0.{revision}"}}"#)
}

fn read_manifest(path: &Path, id: &WorkspaceId) -> Result<WorkspacePluginManifest, Error> {
    let manifest = WorkspacePluginManifest::from_json(&fs::read(path.join(MANIFEST))?)
        .map_err(|_| Error::Manifest)?;
    if manifest.workspace_id != *id || manifest.bundle_revision == 0 {
        return Err(Error::Manifest);
    }
    Ok(manifest)
}

/// TriggerSync publishes the manifest, Claude descriptor and skill tree as one
/// directory. Neither a launch nor an inspection can update the pinned revision.
pub fn sync_workspace_bundle(
    router_root: &Path,
    workspace_id: &WorkspaceId,
    bundle: &WorkspaceSkillBundle,
) -> Result<ProjectionReport, Error> {
    verify_workspace_skill_bundle(bundle)?;
    if bundle.revision == 0 {
        return Err(Error::Manifest);
    }
    let root = router_root.join(STORE);
    fs::create_dir_all(&root)?;
    let lock = File::open(&root)?;
    lock.lock()?;
    let path = root.join(workspace_id.as_str());
    let manifest = WorkspacePluginManifest::for_bundle(workspace_id, bundle);
    let plugin = descriptor(bundle.revision);
    let current = read_manifest(&path, workspace_id).ok();
    if current.as_ref().is_some_and(|old| {
        old.bundle_revision > bundle.revision
            || (old.bundle_revision == bundle.revision && old.digest != bundle.expected_digest)
    }) {
        return Err(Error::RevisionConflict);
    }
    if current.as_ref() == Some(&manifest)
        && fs::read_to_string(path.join(PLUGIN)).is_ok_and(|current| current == plugin)
        && tree::matches_tree(&path.join("skills"), &bundle.skills)
    {
        return Ok(projected(bundle));
    }
    let manifest = manifest.to_json().map_err(|_| Error::Manifest)?;
    tree::replace_directory(&path, |dir| {
        tree::write_skills(&dir.join("skills"), &bundle.skills)?;
        write_if_changed(&dir.join(PLUGIN), plugin.as_bytes(), 0o644)?;
        write_if_changed(&dir.join(MANIFEST), &manifest, 0o644)?;
        Ok(())
    })?;
    Ok(projected(bundle))
}

/// Compilers need the local files. The digest belongs to the revision verified at sync.
pub fn synced_workspaces(router_root: &Path) -> Result<Vec<SyncedWorkspace>, Error> {
    read_workspaces(router_root)?
        .into_iter()
        .map(|(_, entry)| entry)
        .collect()
}

pub type WorkspaceResults =
    std::collections::BTreeMap<WorkspaceId, Result<ProjectionReport, Error>>;

#[derive(Debug)]
pub struct ProfileSync<T> {
    pub home: T,
    pub workspaces: WorkspaceResults,
}

pub fn project_workspaces(
    root: &Path,
    mut write: impl FnMut(SyncedWorkspace) -> Result<ProjectionReport, Error>,
) -> Result<WorkspaceResults, Error> {
    Ok(verified_workspaces(root)?
        .into_iter()
        .map(|(id, entry)| (id, entry.and_then(&mut write)))
        .collect())
}

/// Retain the identity of a damaged copy so readers can process its siblings.
pub fn verified_workspaces(root: &Path) -> Result<Vec<WorkspaceRead>, Error> {
    Ok(read_workspaces(root)?
        .into_iter()
        .map(|(id, entry)| {
            let verified = entry.and_then(|workspace| {
                verify_workspace_skill_bundle(&workspace.bundle)?;
                Ok(workspace)
            });
            (id, verified)
        })
        .collect())
}

pub type WorkspaceRead = (WorkspaceId, Result<SyncedWorkspace, Error>);
fn read_workspaces(router_root: &Path) -> Result<Vec<WorkspaceRead>, Error> {
    let root = std::path::absolute(router_root)?.join(STORE);
    if !root.try_exists()? {
        return Ok(Vec::new());
    }
    let lock = File::open(&root)?;
    lock.lock_shared()?;
    let mut workspaces = Vec::new();
    for entry in fs::read_dir(&root)? {
        let entry = entry?;
        let Some(id) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<WorkspaceId>().ok())
        else {
            continue;
        };
        let result = read_workspace(entry.path(), &id);
        workspaces.push((id, result));
    }
    workspaces.sort_by(|left, right| left.0.cmp(&right.0));
    Ok(workspaces)
}

fn read_workspace(path: PathBuf, id: &WorkspaceId) -> Result<SyncedWorkspace, Error> {
    let manifest = read_manifest(&path, id)?;
    let bundle = WorkspaceSkillBundle {
        revision: manifest.bundle_revision,
        expected_digest: manifest.digest,
        skills: tree::read_skills(&path.join("skills"))?,
    };
    Ok(SyncedWorkspace {
        workspace_id: id.clone(),
        bundle,
        plugin_path: path,
    })
}

/// Claude opens the plugin itself. Route only the requested workspace.
pub fn workspace_plugin_paths(
    router_root: &Path,
    workspace_id: &WorkspaceId,
) -> Result<Vec<PathBuf>, Error> {
    let path = std::path::absolute(router_root)?
        .join(STORE)
        .join(workspace_id.as_str());
    if !path.try_exists()? {
        return Ok(Vec::new());
    }
    read_manifest(&path, workspace_id)?;
    Ok(vec![path])
}
