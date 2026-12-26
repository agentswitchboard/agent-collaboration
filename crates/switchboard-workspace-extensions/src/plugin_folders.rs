//! Where plugins lie on this Mac, and how a folder gets there whole.
use crate::{PluginError, PluginName, PluginProgram};
use serde::{Serialize, de::DeserializeOwned};
use std::{
    fs::{self, File},
    io,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};
use workspace_ids::WorkspaceId;

/// Published results. The skills copy joins them in the next pass.
const RESULTS_FOLDER: &str = "workspace-plugin-results";
/// Downloaded and not confirmed. No program searches here and no session can read it.
const REVIEW_FOLDER: &str = "workspace-plugins-review";
/// Marks a folder that is still being built. A kill leaves it for the next Router start.
pub(crate) const STAGE_PREFIX: &str = ".stage-";

pub(crate) fn results_root(router_root: &Path) -> Result<PathBuf, PluginError> {
    Ok(std::path::absolute(router_root)?.join(RESULTS_FOLDER))
}

pub(crate) fn review_root(router_root: &Path) -> Result<PathBuf, PluginError> {
    Ok(std::path::absolute(router_root)?.join(REVIEW_FOLDER))
}

/// One prepared review: the list, and one folder per plugin that can be chosen.
pub(crate) struct ReviewFolder(PathBuf);

impl ReviewFolder {
    pub(crate) const fn at(path: PathBuf) -> Self {
        Self(path)
    }

    pub(crate) fn of_workspace(
        router_root: &Path,
        workspace_id: &WorkspaceId,
    ) -> Result<Self, PluginError> {
        Ok(Self(review_root(router_root)?.join(workspace_id.as_str())))
    }

    pub(crate) fn path(&self) -> &Path {
        &self.0
    }

    pub(crate) fn list(&self) -> PathBuf {
        self.0.join("prepared.json")
    }

    pub(crate) fn plugin(&self, name: &PluginName) -> PathBuf {
        self.0.join("plugins").join(name.as_str())
    }
}

pub(crate) fn result_folder(workspace: &Path, number: u64) -> PathBuf {
    workspace.join(format!("p{number}"))
}

pub(crate) fn result_number(folder_name: &str) -> Option<u64> {
    let digits = folder_name.strip_prefix('p')?;
    let number: u64 = digits.parse().ok()?;
    (number.to_string() == digits).then_some(number)
}

/// The folder that a program's sessions attach to.
pub(crate) fn program_folder(result: &Path, program: PluginProgram) -> PathBuf {
    result.join(program.folder_name())
}

/// The numbers of the results that lie in a workspace's folder, named or not.
pub(crate) fn result_numbers(workspace: &Path) -> Result<Vec<u64>, PluginError> {
    let mut numbers = Vec::new();
    for entry in entries_if_present(workspace)? {
        if let Some(number) = entry.file_name().to_str().and_then(result_number) {
            numbers.push(number);
        }
    }
    numbers.sort_unstable();
    Ok(numbers)
}

/// Each program expects its own folders around a plugin.
pub(crate) fn plugin_folder(
    result: &Path,
    program: PluginProgram,
    name: &PluginName,
    number: u64,
) -> PathBuf {
    let root = program_folder(result, program);
    match program {
        PluginProgram::Claude => root.join(name.as_str()),
        PluginProgram::Codex => root.join(name.as_str()).join(format!("0.0.{number}")),
        PluginProgram::Antigravity => root.join(".agents/plugins").join(name.as_str()),
    }
}

/// Held only for reading or changing which folder counts, never for a copy or a download.
pub(crate) fn lock_folder(folder: &Path) -> Result<File, PluginError> {
    fs::create_dir_all(folder)?;
    let lock = File::open(folder)?;
    lock.lock()?;
    Ok(lock)
}

pub(crate) fn entries_if_present(folder: &Path) -> Result<Vec<fs::DirEntry>, PluginError> {
    match fs::read_dir(folder) {
        Ok(entries) => Ok(entries.collect::<io::Result<_>>()?),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error.into()),
    }
}

/// None without the file. A file that cannot be understood is a damaged record.
pub(crate) fn read_record<T: DeserializeOwned>(path: &Path) -> Result<Option<T>, PluginError> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|_| PluginError::DamagedRecord),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

pub(crate) fn write_record(path: &Path, record: &impl Serialize) -> Result<(), PluginError> {
    let bytes = serde_json::to_vec(record).map_err(|_| PluginError::DamagedRecord)?;
    crate::skill_projection::write_if_changed(path, &bytes, 0o644)?;
    Ok(())
}

/// Permission bits only guard against accidents. The digest check is what counts.
pub(crate) fn make_read_only(path: &Path) -> Result<(), PluginError> {
    let metadata = fs::symlink_metadata(path)?;
    if metadata.is_dir() {
        for entry in fs::read_dir(path)? {
            make_read_only(&entry?.path())?;
        }
    }
    let mode = metadata.permissions().mode() & 0o555;
    fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
    Ok(())
}

/// Also removes a read-only folder. A folder that is already gone is fine.
pub(crate) fn remove_folder(path: &Path) -> Result<(), PluginError> {
    if path.try_exists()? {
        make_folders_writable(path)?;
        fs::remove_dir_all(path)?;
    }
    Ok(())
}

fn make_folders_writable(path: &Path) -> io::Result<()> {
    if fs::symlink_metadata(path)?.is_dir() {
        fs::set_permissions(path, fs::Permissions::from_mode(0o755))?;
        for entry in fs::read_dir(path)? {
            make_folders_writable(&entry?.path())?;
        }
    }
    Ok(())
}

/// The space that the files of a folder take, without reading them.
pub(crate) fn folder_bytes(path: &Path) -> Result<u64, PluginError> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_dir() {
        return Ok(metadata.len());
    }
    let mut bytes = 0;
    for entry in fs::read_dir(path)? {
        bytes += folder_bytes(&entry?.path())?;
    }
    Ok(bytes)
}
