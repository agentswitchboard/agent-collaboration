//! Publish exactly what a person confirmed, as one new folder that never changes.
use crate::{
    ConfirmationMismatch, FilesDigest, MacRun, PluginError, PluginName, PluginProgram,
    PreparedPlugins, PreparedState,
    folder_contents::read_folder_contents,
    plugin_folders::{
        ReviewFolder, STAGE_PREFIX, entries_if_present, folder_bytes, lock_folder, make_read_only,
        plugin_folder, read_record, remove_folder, result_folder, result_number, result_numbers,
        results_root, review_root,
    },
    plugin_verification::is_intact,
    published_record::{PublishedRecord, PublishedResult, WorkspaceResults},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};
use workspace_ids::WorkspaceId;

/// For all plugin folders of this Mac together, replaced ones included.
pub const MAX_PUBLISHED_BYTES: u64 = 512 * 1024 * 1024;

/// What the person said yes to.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PluginConfirmation {
    /// Of the prepared files that were shown.
    pub digest: FilesDigest,
    pub plugins: BTreeSet<PluginName>,
    /// The programs that were shown.
    pub programs: BTreeSet<PluginProgram>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PublishedPlugins {
    /// The result's number on this Mac.
    pub number: u64,
}

/// The states between which a kill can fall.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PublicationStep {
    PluginCopied,
    StageComplete,
    FolderMoved,
    RecordWritten,
}

pub fn publish_confirmed_plugins(
    router_root: &Path,
    workspace_id: &WorkspaceId,
    confirmation: &PluginConfirmation,
    run: &MacRun,
) -> Result<PublishedPlugins, PluginError> {
    publish_with_limit(
        router_root,
        workspace_id,
        confirmation,
        run,
        MAX_PUBLISHED_BYTES,
        &mut |_| {},
    )
}

pub(crate) fn publish_with_limit(
    router_root: &Path,
    workspace_id: &WorkspaceId,
    confirmation: &PluginConfirmation,
    run: &MacRun,
    limit: u64,
    reached: &mut dyn FnMut(PublicationStep),
) -> Result<PublishedPlugins, PluginError> {
    // Publications go one after another, and no preparation replaces the files meanwhile.
    let _publications = lock_folder(&review_root(router_root)?)?;
    let results = WorkspaceResults::of(router_root, workspace_id)?;
    let record = match results.read() {
        Err(PluginError::DamagedRecord) => None,
        record => record?,
    };
    let review = ReviewFolder::of_workspace(router_root, workspace_id)?;
    if let Some(PublishedRecord { current, .. }) = &record
        && current.prepared.digest() == &confirmation.digest
        && current.chosen == confirmation.plugins
        && current.prepared.programs() == &confirmation.programs
        && is_intact(&results.folder, current)
    {
        // A repeated confirmation, also after a kill between the last two steps.
        remove_confirmed_review(&review, workspace_id, &confirmation.digest)?;
        return Ok(PublishedPlugins {
            number: current.number,
        });
    }

    let prepared = confirmed_review(&review, workspace_id, confirmation)?;
    let chosen: Vec<_> = chosen_plugins(&prepared, confirmation).collect();
    let needed = chosen
        .iter()
        .map(|(_, programs, bytes)| bytes.saturating_mul(programs.len() as u64))
        .sum();
    check_space(&results_root(router_root)?, needed, limit)?;

    fs::create_dir_all(&results.folder)?;
    let present = result_numbers(&results.folder)?;
    let number = 1 + present
        .iter()
        .copied()
        .chain(record.iter().map(|record| record.current.number))
        .max()
        .unwrap_or(0);
    let stage = tempfile::Builder::new()
        .prefix(STAGE_PREFIX)
        .tempdir_in(&results.folder)?;
    let next = stage.path().join("ready");
    fs::create_dir(&next)?;
    for (name, programs, _) in chosen {
        for program in programs {
            let destination = plugin_folder(&next, *program, name, number);
            copy_folder(&review.plugin(name), &destination)?;
            reached(PublicationStep::PluginCopied);
        }
    }
    // The outer folder stays writable, because a read-only one cannot be moved.
    for entry in fs::read_dir(&next)? {
        make_read_only(&entry?.path())?;
    }
    reached(PublicationStep::StageComplete);

    let known = record.map(|record| record.replaced).unwrap_or_default();
    let replaced = present
        .into_iter()
        .map(|old| (old, known.get(&old).unwrap_or(run).clone()))
        .collect::<BTreeMap<_, _>>();
    {
        let _results = lock_folder(&results_root(router_root)?)?;
        fs::rename(&next, result_folder(&results.folder, number))?;
        reached(PublicationStep::FolderMoved);
        results.write(&PublishedRecord {
            current: PublishedResult {
                number,
                prepared,
                chosen: confirmation.plugins.clone(),
            },
            replaced,
        })?;
        reached(PublicationStep::RecordWritten);
    }
    remove_folder(review.path())?;
    Ok(PublishedPlugins { number })
}

/// The review, if it is the one that was confirmed and nobody changed it since.
fn confirmed_review(
    review: &ReviewFolder,
    workspace_id: &WorkspaceId,
    confirmation: &PluginConfirmation,
) -> Result<PreparedPlugins, PluginError> {
    use ConfirmationMismatch as Mismatch;
    let refused = |mismatch| Err(PluginError::ConfirmationRefused(mismatch));
    let Some(prepared) = read_record::<PreparedPlugins>(&review.list())? else {
        return refused(Mismatch::NothingPrepared);
    };
    let prepared = prepared.checked(workspace_id)?;
    if prepared.digest() != &confirmation.digest {
        return refused(Mismatch::Files);
    }
    if prepared.programs() != &confirmation.programs {
        return refused(Mismatch::Programs);
    }
    if chosen_plugins(&prepared, confirmation).count() != confirmation.plugins.len() {
        return refused(Mismatch::Plugins);
    }
    for plugin in prepared.plugins() {
        if let PreparedState::Ready { digest, .. } = &plugin.state
            && !read_folder_contents(&review.plugin(&plugin.reference.name))
                .is_ok_and(|contents| contents.digest == *digest)
        {
            return refused(Mismatch::Files);
        }
    }
    Ok(prepared)
}

fn chosen_plugins<'a>(
    prepared: &'a PreparedPlugins,
    confirmation: &'a PluginConfirmation,
) -> impl Iterator<Item = (&'a PluginName, &'a BTreeSet<PluginProgram>, u64)> {
    prepared.plugins().iter().filter_map(|plugin| {
        let name = &plugin.reference.name;
        match &plugin.state {
            PreparedState::Ready {
                programs, bytes, ..
            } if confirmation.plugins.contains(name) => Some((name, programs, *bytes)),
            PreparedState::Ready { .. } | PreparedState::Refused { .. } => None,
        }
    })
}

fn remove_confirmed_review(
    review: &ReviewFolder,
    workspace_id: &WorkspaceId,
    digest: &FilesDigest,
) -> Result<(), PluginError> {
    let left = read_record::<PreparedPlugins>(&review.list())?
        .and_then(|prepared| prepared.checked(workspace_id).ok());
    if left.is_some_and(|prepared| prepared.digest() == digest) {
        remove_folder(review.path())?;
    }
    Ok(())
}

/// Nothing that may be in use is deleted to make room.
fn check_space(results_root: &Path, needed: u64, limit: u64) -> Result<(), PluginError> {
    let (mut used, mut in_use) = (0_u64, 0_u64);
    for workspace in entries_if_present(results_root)? {
        let current = read_record::<PublishedRecord>(&workspace.path().join("manifest.json"))
            .ok()
            .flatten()
            .map(|record| record.current.number);
        for result in entries_if_present(&workspace.path())? {
            let Some(number) = result.file_name().to_str().and_then(result_number) else {
                continue;
            };
            let bytes = folder_bytes(&result.path())?;
            used += bytes;
            // Without a readable record a restart cannot tell which one counts.
            if current.is_none_or(|current| current == number) {
                in_use += bytes;
            }
        }
    }
    if used.saturating_add(needed) > limit {
        return Err(PluginError::StorageFull {
            used,
            needed,
            limit,
            freed_by_restart: used - in_use,
        });
    }
    Ok(())
}

/// The files were checked against their digest, and they are checked again before each use.
/// So a copy that a power cut left incomplete is found, and is not forced to disk here.
fn copy_folder(from: &Path, to: &Path) -> Result<(), PluginError> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let destination = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_folder(&entry.path(), &destination)?;
        } else {
            fs::copy(entry.path(), destination)?;
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "plugin_publication_test.rs"]
mod tests;
