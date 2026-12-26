//! Traverse the session's own folder on a blocking worker, without following links.
use crate::session_command_adapter::HostSessionCommandAdapter;
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use std::{
    collections::BTreeSet,
    fs,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use switchboard_session_command_service::SessionFileSearch;
use switchboard_session_payloads::session_client::{
    FileEntry, FileFilter, FileKind, FileRefusal, FileResults, FileStop,
};

const SEARCH_TIME: Duration = Duration::from_millis(300);
impl SessionFileSearch for HostSessionCommandAdapter {
    fn find_files(
        &self,
        folder: String,
        query: String,
        kind: FileFilter,
        limit: u8,
        cancelled: Arc<AtomicBool>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<FileResults>> + Send + '_>> {
        let clock = self.supervisor.clock();
        Box::pin(async move {
            let deadline = clock.monotonic_now().after(SEARCH_TIME);
            let worker_clock = clock.clone();
            let work = tokio::task::spawn_blocking(move || {
                search(Path::new(&folder), &query, kind, limit, || {
                    cancelled.load(Ordering::Acquire) || worker_clock.monotonic_now() >= deadline
                })
            });
            match router_clock::timeout(clock.as_ref(), SEARCH_TIME, work).await {
                Ok(answer) => answer.ok(),
                Err(_) => Some(FileResults::Found {
                    entries: Vec::new(),
                    truncated: true,
                    stopped_by: Some(FileStop::Time),
                }),
            }
        })
    }
}

fn visible_entry<'a>(root: &Path, path: &'a Path) -> Option<(&'a str, &'a str)> {
    let relative = path.strip_prefix(root).ok()?.to_str()?;
    let name = path.file_name()?.to_str()?;
    if name == ".git"
        || relative.chars().any(char::is_control)
        || relative.contains('\\')
        || relative.split('/').next()?.contains(':')
    {
        return None;
    }
    Some((relative, name))
}

fn matches_letters(candidate: &str, query: &str) -> bool {
    let mut letters = candidate.chars().flat_map(char::to_lowercase);
    query
        .chars()
        .all(|wanted| letters.any(|letter| letter == wanted))
}

fn search(
    root: &Path,
    query: &str,
    filter: FileFilter,
    limit: u8,
    expired: impl Fn() -> bool,
) -> FileResults {
    let missing = FileResults::Refused {
        refused: FileRefusal::FolderMissing,
    };
    let Ok(root) = root.canonicalize() else {
        return missing;
    };
    if !root.is_dir() {
        return missing;
    }
    let mut walk = FolderSearch {
        root: &root,
        query: query.to_lowercase(),
        filter,
        limit: usize::from(limit),
        expired: &expired,
        entries: BTreeSet::new(),
        seen: 0,
        truncated: false,
        stopped_by: None,
        rules: Vec::new(),
    };
    walk.visit(&root, 0);
    let entries = walk
        .entries
        .into_iter()
        .map(|(_, _, path, directory)| FileEntry {
            path,
            kind: if directory {
                FileKind::Directory
            } else {
                FileKind::File
            },
        })
        .collect();
    FileResults::Found {
        entries,
        truncated: walk.truncated,
        stopped_by: walk.stopped_by,
    }
}

struct FolderSearch<'a> {
    root: &'a Path,
    query: String,
    filter: FileFilter,
    limit: usize,
    expired: &'a dyn Fn() -> bool,
    entries: BTreeSet<(bool, usize, String, bool)>,
    seen: usize,
    truncated: bool,
    stopped_by: Option<FileStop>,
    rules: Vec<Gitignore>,
}

impl FolderSearch<'_> {
    fn visit(&mut self, folder: &Path, depth: usize) {
        let Ok(children) = fs::read_dir(folder) else {
            self.truncated = true;
            return;
        };
        let ignore = folder.join(".gitignore");
        let before = self.rules.len();
        if ignore.symlink_metadata().is_ok_and(|m| m.is_file()) {
            let mut builder = GitignoreBuilder::new(folder);
            if builder.add(ignore).is_some() {
                self.truncated = true;
            }
            if let Ok(rules) = builder.build() {
                self.rules.push(rules);
            }
        }
        for child in children {
            if self.stopped_by.is_some() {
                break;
            }
            if (self.expired)() || self.seen >= 50_000 {
                self.truncated = true;
                self.stopped_by = Some(if self.seen >= 50_000 {
                    FileStop::Entries
                } else {
                    FileStop::Time
                });
                break;
            }
            self.seen += 1;
            let Ok(child) = child else {
                self.truncated = true;
                continue;
            };
            let path = child.path();
            let Some((relative, name)) = visible_entry(self.root, &path) else {
                continue;
            };
            let Ok(ty) = child.file_type() else {
                self.truncated = true;
                continue;
            };
            let directory = ty.is_dir();
            if self
                .rules
                .iter()
                .rev()
                .map(|r| r.matched(&path, directory))
                .find(|m| !m.is_none())
                .is_some_and(|m| m.is_ignore())
            {
                continue;
            }
            if !matches!(
                (self.filter, directory),
                (FileFilter::File, true) | (FileFilter::Directory, false)
            ) {
                let name_match = matches_letters(name, &self.query);
                if name_match || matches_letters(relative, &self.query) {
                    self.entries.insert((
                        !name_match,
                        relative.chars().count(),
                        relative.to_owned(),
                        directory,
                    ));
                    if self.entries.len() > self.limit {
                        self.truncated = true;
                        self.entries.pop_last();
                    }
                }
            }
            if directory && !self.query.is_empty() {
                if depth + 1 < 32 {
                    self.visit(&path, depth + 1);
                } else {
                    self.truncated = true;
                }
            }
        }
        self.rules.truncate(before);
    }
}

#[cfg(test)]
#[path = "session_file_search_test.rs"]
mod tests;
