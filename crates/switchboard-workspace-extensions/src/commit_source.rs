//! Where the files of a pinned commit come from. Tests replace this trait and need no network.
use crate::{GitHubCommit, PluginError, PluginFolder};
use std::{future::Future, path::Path, pin::Pin};
use tokio_util::sync::CancellationToken;

pub type SourceFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, PluginError>> + Send + 'a>>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CommitDownload {
    Complete { bytes: u64 },
    OverLimit { reached: u64 },
}

/// One entry below the plugin's folder. A folder comes before everything inside it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CommitEntry {
    Folder {
        path: String,
    },
    File {
        path: String,
        object: String,
        size: u64,
        executable: bool,
    },
}

/// What one Sync may still write.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WriteAllowance {
    pub bytes: u64,
    pub files: usize,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum FolderListing {
    Complete(Vec<CommitEntry>),
    /// The listing stopped as soon as a limit was passed.
    OverLimit {
        bytes: u64,
        files: usize,
    },
}

/// The `store` is a folder of this one download. Nothing in it is ever run.
pub trait CommitSource: Send + Sync {
    /// Download one commit into the store, which does not exist yet.
    fn download<'a>(
        &'a self,
        commit: &'a GitHubCommit,
        store: &'a Path,
        limit_bytes: u64,
        cancel: &'a CancellationToken,
    ) -> SourceFuture<'a, CommitDownload>;

    /// The sizes are known before anything is written. A link refuses the plugin.
    fn list_folder<'a>(
        &'a self,
        commit: &'a GitHubCommit,
        folder: &'a PluginFolder,
        store: &'a Path,
        allowance: WriteAllowance,
        cancel: &'a CancellationToken,
    ) -> SourceFuture<'a, FolderListing>;

    /// Write plain contents into an existing, empty folder.
    fn write_files<'a>(
        &'a self,
        store: &'a Path,
        entries: &'a [CommitEntry],
        destination: &'a Path,
        cancel: &'a CancellationToken,
    ) -> SourceFuture<'a, ()>;
}
