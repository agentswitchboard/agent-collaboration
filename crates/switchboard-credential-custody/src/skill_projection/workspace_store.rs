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
    if read_manifest(&path, workspace_id).is_ok_and(|current| current == manifest)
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
    let root = std::path::absolute(router_root)?.join(STORE);
    if !root.try_exists()? {
        return Ok(Vec::new());
    }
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
        let path = entry.path();
        let manifest = read_manifest(&path, &id)?;
        let bundle = WorkspaceSkillBundle {
            revision: manifest.bundle_revision,
            expected_digest: manifest.digest,
            skills: tree::read_skills(&path.join("skills"))?,
        };
        workspaces.push(SyncedWorkspace {
            workspace_id: id,
            bundle,
            plugin_path: path,
        });
    }
    workspaces.sort_by(|left, right| left.workspace_id.cmp(&right.workspace_id));
    Ok(workspaces)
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
