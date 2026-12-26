//! Download for review: fetch each pinned plugin, read what it declares and keep the files
//! where no program looks. Nothing of a plugin is run.
use crate::{
    CommitDownload, CommitEntry, CommitSource, FolderListing, GitHubCommit, PluginError,
    PluginFolder, PluginProgram, PluginReference, PluginSource, PreparationRequest, PreparedPlugin,
    PreparedPlugins, PreparedState, WriteAllowance,
    folder_contents::read_folder_contents,
    plugin_folders::{ReviewFolder, STAGE_PREFIX, lock_folder, review_root, write_record},
    plugin_verification::intact_result_for,
    skill_projection::move_directory_into_place,
    startup_declarations::{declared_startups, is_packaged_for, startup_rules},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};
use tokio_util::sync::CancellationToken;

/// Limits for one whole Sync, over all its plugins. There is no time limit: a person
/// can cancel.
pub const MAX_DOWNLOAD_BYTES: u64 = 64 * 1024 * 1024;
pub const MAX_WRITTEN_BYTES: u64 = 64 * 1024 * 1024;
pub const MAX_WRITTEN_FILES: usize = 10_000;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PreparationOutcome {
    /// Exactly this is published and intact. Nothing was fetched or changed.
    AlreadyPublished(PreparedPlugins),
    /// Waits for a confirmation.
    ReadyForReview(PreparedPlugins),
}

pub async fn prepare_workspace_plugins(
    router_root: &Path,
    request: &PreparationRequest,
    source: &dyn CommitSource,
    cancel: &CancellationToken,
) -> Result<PreparationOutcome, PluginError> {
    let request = ordered_by_name(request)?;
    let (root, wanted) = (router_root.to_owned(), request.clone());
    if let Some(published) = blocking(move || intact_result_for(&root, &wanted)).await? {
        return Ok(PreparationOutcome::AlreadyPublished(published));
    }

    let review_root = review_root(router_root)?;
    std::fs::create_dir_all(&review_root)?;
    let stage = tempfile::Builder::new()
        .prefix(STAGE_PREFIX)
        .tempdir_in(&review_root)?;
    let next = ReviewFolder::at(stage.path().join("ready"));
    std::fs::create_dir_all(next.path().join("plugins"))?;

    let mut sync = Sync {
        source,
        cancel,
        programs: &request.programs,
        stores: stage.path(),
        commits: BTreeMap::new(),
        downloaded: 0,
        written: WriteAllowance { bytes: 0, files: 0 },
        stopped: None,
    };
    let mut plugins = Vec::with_capacity(request.plugins.len());
    for reference in &request.plugins {
        let folder = next.plugin(&reference.name);
        let state = match sync.prepare(reference, &folder).await {
            Ok(state) => state,
            Err(error) => match error.code() {
                Some(code) => {
                    remove_partial(&folder)?;
                    PreparedState::Refused {
                        code,
                        reason: error.to_string(),
                    }
                }
                None => return Err(error),
            },
        };
        plugins.push(PreparedPlugin {
            reference: reference.clone(),
            state,
        });
    }

    let PreparationRequest {
        workspace_id,
        programs,
        ..
    } = request;
    let rules = programs
        .into_iter()
        .map(|program| (program, startup_rules(program)))
        .collect();
    let prepared = PreparedPlugins::new(workspace_id.clone(), rules, plugins);
    write_record(&next.list(), &prepared)?;
    if cancel.is_cancelled() {
        return Err(PluginError::Cancelled);
    }
    let destination = ReviewFolder::of_workspace(router_root, &workspace_id)?;
    // A publication in progress holds this lock while it copies the old review.
    blocking(move || {
        let _lock = lock_folder(&review_root)?;
        move_directory_into_place(next.path(), destination.path())?;
        drop(stage);
        Ok(())
    })
    .await?;
    Ok(PreparationOutcome::ReadyForReview(prepared))
}

fn ordered_by_name(request: &PreparationRequest) -> Result<PreparationRequest, PluginError> {
    let mut request = request.clone();
    request.plugins.sort_by(|a, b| a.name.cmp(&b.name));
    if request
        .plugins
        .windows(2)
        .any(|pair| matches!(pair, [first, second] if first.name == second.name))
    {
        return Err(PluginError::invalid("two plugins have the same name"));
    }
    Ok(request)
}

fn remove_partial(folder: &Path) -> Result<(), PluginError> {
    match std::fs::remove_dir_all(folder) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.into()),
        Ok(()) | Err(_) => Ok(()),
    }
}

pub(crate) async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, PluginError> + Send + 'static,
) -> Result<T, PluginError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| PluginError::Io(std::io::Error::other(error)))?
}

/// Why a commit gave no files, to say the same of its other plugins.
#[derive(Clone)]
enum CommitState {
    Stored(PathBuf),
    Unreadable(&'static str),
}

/// One Sync and what it has used of its limits.
struct Sync<'a> {
    source: &'a dyn CommitSource,
    cancel: &'a CancellationToken,
    programs: &'a BTreeSet<PluginProgram>,
    stores: &'a Path,
    commits: BTreeMap<GitHubCommit, CommitState>,
    downloaded: u64,
    written: WriteAllowance,
    /// Set when a limit is passed. The Sync does not go on: every later plugin is refused.
    stopped: Option<String>,
}

impl Sync<'_> {
    async fn prepare(
        &mut self,
        reference: &PluginReference,
        folder: &Path,
    ) -> Result<PreparedState, PluginError> {
        if let Some(reason) = &self.stopped {
            return Err(PluginError::invalid(reason));
        }
        let PluginSource::GitHub {
            commit,
            folder: source_folder,
        } = &reference.source;
        let store = self.commit_store(commit).await?;
        let entries = self
            .listed_within_limits(commit, source_folder, &store)
            .await?;
        tokio::fs::create_dir(folder).await?;
        self.source
            .write_files(&store, &entries, folder, self.cancel)
            .await?;

        let (root, name, shown) = (
            folder.to_owned(),
            reference.name.clone(),
            self.programs.clone(),
        );
        blocking(move || {
            let mut programs = BTreeSet::new();
            let mut startups = Vec::new();
            for program in shown {
                if is_packaged_for(&root, program)? {
                    startups.extend(declared_startups(&root, program, &name)?);
                    programs.insert(program);
                }
            }
            if programs.is_empty() {
                return Err(PluginError::Unusable);
            }
            let contents = read_folder_contents(&root)?;
            Ok(PreparedState::Ready {
                programs,
                startups,
                digest: contents.digest,
                bytes: contents.bytes,
            })
        })
        .await
    }

    async fn commit_store(&mut self, commit: &GitHubCommit) -> Result<PathBuf, PluginError> {
        if !self.commits.contains_key(commit) {
            let state = self.download(commit).await?;
            self.commits.insert(commit.clone(), state);
        }
        match self.commits.get(commit) {
            Some(CommitState::Stored(store)) => Ok(store.clone()),
            Some(CommitState::Unreadable(reason)) => Err(PluginError::SourceUnreadable(reason)),
            None => Err(PluginError::SourceUnreadable("the commit was not read")),
        }
    }

    async fn download(&mut self, commit: &GitHubCommit) -> Result<CommitState, PluginError> {
        let store = self.stores.join(format!("git-{}", self.commits.len()));
        let left = MAX_DOWNLOAD_BYTES.saturating_sub(self.downloaded);
        let download = self
            .source
            .download(commit, &store, left, self.cancel)
            .await;
        match download {
            Ok(CommitDownload::Complete { bytes }) if bytes <= left => {
                self.downloaded += bytes;
                Ok(CommitState::Stored(store))
            }
            Ok(
                CommitDownload::Complete { bytes: reached } | CommitDownload::OverLimit { reached },
            ) => Err(self.stop(format!(
                "the download of this Sync reached {} bytes, and its limit is \
                 {MAX_DOWNLOAD_BYTES} bytes",
                self.downloaded.saturating_add(reached)
            ))),
            Err(PluginError::SourceUnreadable(reason)) => Ok(CommitState::Unreadable(reason)),
            Err(error) => Err(error),
        }
    }

    /// Checked before the first file of the plugin is written.
    async fn listed_within_limits(
        &mut self,
        commit: &GitHubCommit,
        folder: &PluginFolder,
        store: &Path,
    ) -> Result<Vec<CommitEntry>, PluginError> {
        let allowance = WriteAllowance {
            bytes: MAX_WRITTEN_BYTES.saturating_sub(self.written.bytes),
            files: MAX_WRITTEN_FILES.saturating_sub(self.written.files),
        };
        let listing = self
            .source
            .list_folder(commit, folder, store, allowance, self.cancel)
            .await?;
        match listing {
            FolderListing::Complete(entries) => {
                for entry in &entries {
                    if let CommitEntry::File { size, .. } = entry {
                        self.written.bytes += size;
                        self.written.files += 1;
                    }
                }
                Ok(entries)
            }
            FolderListing::OverLimit { bytes, files } => Err(self.stop(format!(
                "the plugins of this Sync reached {} bytes in {} files, and the limit is \
                 {MAX_WRITTEN_BYTES} bytes and {MAX_WRITTEN_FILES} files",
                self.written.bytes.saturating_add(bytes),
                self.written.files.saturating_add(files),
            ))),
        }
    }

    fn stop(&mut self, reason: String) -> PluginError {
        self.stopped = Some(reason.clone());
        PluginError::Invalid(reason)
    }
}

#[cfg(test)]
#[path = "plugin_preparation_test.rs"]
mod tests;
