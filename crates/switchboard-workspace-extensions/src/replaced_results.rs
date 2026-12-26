//! At a Router start, before any session opens: remove what no session can still use.
use crate::{
    MacRun, PluginError,
    plugin_folders::{
        entries_if_present, folder_bytes, lock_folder, remove_folder, result_folder,
        result_numbers, results_root, review_root,
    },
    published_record::{PublishedRecord, WorkspaceResults},
};
use std::{os::unix::ffi::OsStrExt, path::Path};
use workspace_ids::WorkspaceId;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ReplacedResultsCleanup {
    pub freed_bytes: u64,
    /// Their record is unreadable, so nothing of theirs was deleted.
    pub damaged: Vec<WorkspaceId>,
}

/// A replaced folder goes only when the Mac has restarted since. A session of this run
/// may still use the others.
pub fn remove_replaced_results(
    router_root: &Path,
    run: &MacRun,
) -> Result<ReplacedResultsCleanup, PluginError> {
    let review_root = review_root(router_root)?;
    let results_root = results_root(router_root)?;
    let mut cleanup = ReplacedResultsCleanup::default();
    let _publications = lock_folder(&review_root)?;
    let _results = lock_folder(&results_root)?;
    remove_unfinished(&review_root)?;
    for entry in entries_if_present(&results_root)? {
        let Some(workspace_id) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<WorkspaceId>().ok())
        else {
            continue;
        };
        remove_unfinished(&entry.path())?;
        let results = WorkspaceResults::of(router_root, &workspace_id)?;
        match results.read() {
            Ok(Some(record)) => cleanup.freed_bytes += clean_workspace(&results, record, run)?,
            // The first publication was killed before its record: no session ever saw it.
            Ok(None) => {
                for number in result_numbers(&results.folder)? {
                    cleanup.freed_bytes += remove_result(&results, number)?;
                }
            }
            Err(_) => cleanup.damaged.push(workspace_id),
        }
    }
    Ok(cleanup)
}

fn clean_workspace(
    results: &WorkspaceResults,
    mut record: PublishedRecord,
    run: &MacRun,
) -> Result<u64, PluginError> {
    let mut freed = 0;
    for number in result_numbers(&results.folder)? {
        // A folder that the record does not name was never published.
        let in_use = number == record.current.number || record.replaced.get(&number) == Some(run);
        if !in_use {
            freed += remove_result(results, number)?;
        }
    }
    let before = record.replaced.len();
    record.replaced.retain(|_, replaced_in| replaced_in == run);
    if record.replaced.len() != before {
        results.write(&record)?;
    }
    Ok(freed)
}

fn remove_result(results: &WorkspaceResults, number: u64) -> Result<u64, PluginError> {
    let folder = result_folder(&results.folder, number);
    let bytes = folder_bytes(&folder)?;
    remove_folder(&folder)?;
    Ok(bytes)
}

/// Every name with a dot in front is work that a kill interrupted: a stage, or the
/// temporary file of a record. Finished folders and records never have one.
fn remove_unfinished(folder: &Path) -> Result<(), PluginError> {
    for entry in entries_if_present(folder)? {
        if !entry.file_name().as_bytes().starts_with(b".") {
            continue;
        }
        if entry.file_type()?.is_dir() {
            remove_folder(&entry.path())?;
        } else {
            std::fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}
