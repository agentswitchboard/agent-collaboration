mod merge;
mod merge_plan;
mod merge_rollback;
mod profile_holders;
mod switch_guard;
mod symlinks;
pub use merge::{MergeMode, MergeReport, MergeRequest, merge_profile_to_shared};
pub use merge_plan::{Action, Collision, MergePlan};
pub use profile_holders::ActiveHolder;
type MergeResult<T> = std::result::Result<T, MergeError>;
#[derive(Debug, thiserror::Error)]
pub enum MergeError {
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Topology(#[from] TopologyAError),
    #[error("Unsafe entry {0}")]
    UnsafeEntry(PathBuf),
    #[error("Unsafe backup path {0}")]
    UnsafeBackupPath(PathBuf),
    #[error("Backup already exists {0}")]
    BackupAlreadyExists(PathBuf),
    #[error("Unexpected symlink {path} to {target}. Migrate the owning profile first.")]
    UnexpectedSymlink { path: PathBuf, target: PathBuf },
    #[error("Unreadable switch state {path}: {reason}")]
    SwitchStateUnreadable { path: PathBuf, reason: String },
    #[error("Outstanding Antigravity account switch at {path}")]
    OutstandingAccountSwitch { path: PathBuf },
    #[error("Active holders {holders:?}")]
    ActiveHolders { holders: Vec<ActiveHolder> },
    #[error("Target collisions {collisions:?}")]
    TargetCollisions { collisions: Vec<Collision> },
    #[error("SQLite check failed at {0}")]
    DatabaseCorrupt(PathBuf),
    #[error("Verification failed at {0}")]
    Changed(PathBuf),
    #[error("Rolled back: {reason}. Backup {backup_dir}")]
    RolledBack { reason: String, backup_dir: PathBuf },
    #[error("Rollback failed: {reason}. Backup {backup_dir}")]
    RollbackFailed { reason: String, backup_dir: PathBuf },
    #[error("Merge verified but quarantine cleanup failed at {path}: {reason}")]
    Cleanup { path: PathBuf, reason: String },
}
use std::{
    fs, io,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};
pub use symlinks::{
    TopologyASymlinkReport, any_profile_has_unmigrated_data, canonical_destination,
    ensure_profile_topology_a_symlinks, verify_profile_topology_a_safety,
};
const HISTORY: &str = "history.jsonl";
pub const TOPOLOGY_A_SHARED_ENTRIES: [&str; 10] = [
    "conversations",
    "brain",
    "annotations",
    "implicit",
    "media_cas",
    "knowledge",
    HISTORY,
    "skills",
    "chapter_titles",
    "plugin_data",
];
#[derive(Debug, thiserror::Error)]
pub enum TopologyAError {
    #[error("Unsafe entry {0}")]
    UnsafeEntry(PathBuf),
    #[error("Conflicting symlink {path}")]
    ConflictingSymlink { path: PathBuf },
    #[error("Unmigrated entries {entries:?}")]
    UnmigratedExistingData { entries: Vec<PathBuf> },
    #[error("Profile matches shared directory")]
    SameAsSharedTarget,
    #[error(transparent)]
    Io(#[from] io::Error),
}
fn metadata(path: &Path) -> io::Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(m) => Ok(Some(m)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}
fn regular(m: &fs::Metadata) -> bool {
    m.is_file() && m.nlink() == 1
}
fn new_file(path: &Path) -> io::Result<fs::File> {
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}
fn create_tree(path: &Path) -> io::Result<()> {
    fs::DirBuilder::new()
        .mode(0o700)
        .recursive(true)
        .create(path)
}
