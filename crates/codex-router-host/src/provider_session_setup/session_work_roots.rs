//! Session directories passed to native provider approval modes.

use std::path::{Path, PathBuf};

/// A provider's work-roots rule, as its startup configured it.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct ProviderWorkRoots {
    /// The configured roots, already expanded to absolute paths.
    pub(crate) roots: Vec<PathBuf>,
}

/// A session's roots beyond its working and scratch folders: the configured
/// list, the project's tmp/, and the roots its creator named, once each.
pub(crate) fn session_work_roots(
    configured: &[PathBuf],
    working_directory: &Path,
    named: &[PathBuf],
) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    for root in configured
        .iter()
        .cloned()
        .chain(std::iter::once(working_directory.join("tmp")))
        .chain(named.iter().cloned())
    {
        if !roots.contains(&root) {
            roots.push(root);
        }
    }
    roots
}

#[cfg(test)]
#[path = "session_work_roots_test.rs"]
mod tests;
