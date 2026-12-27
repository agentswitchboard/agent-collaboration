//! Traverse the session's own folder on a blocking worker, without following links.
use crate::session_command_adapter::HostSessionCommandAdapter;
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use std::{
    collections::{BTreeSet, VecDeque},
    fs,
    path::{Path, PathBuf},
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
const FILESYSTEM_TIMEOUT: Duration = Duration::from_secs(1);
impl SessionFileSearch for HostSessionCommandAdapter {
    fn find_files(
        &self,
        folder: String,
        query: String,
        kind: FileFilter,
        limit: u8,
        cancelled: Arc<AtomicBool>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<FileResults>> + Send + '_>> {
        Box::pin(search_on_worker(
            self.supervisor.clock(),
            folder,
            query,
            kind,
            limit,
            move || cancelled.load(Ordering::Acquire),
        ))
    }
}

async fn search_on_worker(
    clock: Arc<dyn router_clock::RuntimeClock>,
    folder: String,
    query: String,
    kind: FileFilter,
    limit: u8,
    cancelled: impl Fn() -> bool + Send + 'static,
) -> Option<FileResults> {
    let start = clock.monotonic_now();
    let deadline = start.after(SEARCH_TIME);
    let worker_clock = clock.clone();
    let work = tokio::task::spawn_blocking(move || {
        search(Path::new(&folder), &query, kind, limit, || {
            cancelled() || worker_clock.monotonic_now() >= deadline
        })
    });
    // Give a walk that reached its own deadline time to return its partial results.
    match router_clock::timeout_at(clock.as_ref(), start.after(FILESYSTEM_TIMEOUT), work).await {
        Ok(answer) => answer.ok(),
        Err(_) => Some(FileResults::Found {
            entries: Vec::new(),
            truncated: true,
            stopped_by: Some(FileStop::Time),
        }),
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
        pending: VecDeque::new(),
    };
    walk.walk_levels();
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
    pending: VecDeque<PendingFolder>,
}

struct PendingFolder {
    path: PathBuf,
    depth: usize,
    rules: Arc<Vec<Gitignore>>,
}

fn ignored(rules: &[Gitignore], path: &Path, directory: bool) -> bool {
    rules
        .iter()
        .rev()
        .map(|rules| rules.matched(path, directory))
        .find(|m| !m.is_none())
        .is_some_and(|m| m.is_ignore())
}

impl FolderSearch<'_> {
    fn extend_rules(&mut self, folder: &Path, rules: &mut Arc<Vec<Gitignore>>) {
        let ignore = folder.join(".gitignore");
        if !ignore.symlink_metadata().is_ok_and(|m| m.is_file()) {
            return;
        }
        let mut builder = GitignoreBuilder::new(folder);
        if builder.add(ignore).is_some() {
            self.truncated = true;
        }
        match builder.build() {
            Ok(matcher) => Arc::make_mut(rules).push(matcher),
            Err(_) => self.truncated = true,
        }
    }

    fn walk_levels(&mut self) {
        let mut rules = Arc::new(Vec::new());
        // Worktrees have a .git file. Stop at the nearest repository in either form.
        if let Some(repo) = self
            .root
            .ancestors()
            .find(|p| p.join(".git").symlink_metadata().is_ok())
        {
            let parents = self
                .root
                .ancestors()
                .skip(1)
                .take_while(|p| p.starts_with(repo))
                .collect::<Vec<_>>();
            for folder in parents.into_iter().rev() {
                if ignored(&rules, folder, true) {
                    rules = Arc::default();
                    break;
                }
                self.extend_rules(folder, &mut rules);
            }
            if ignored(&rules, self.root, true) {
                rules = Arc::default();
            }
        }
        self.pending.push_back(PendingFolder {
            path: self.root.to_owned(),
            depth: 0,
            rules,
        });
        while let Some(folder) = self.pending.pop_front() {
            if self.stop_requested() {
                break;
            }
            self.visit(folder);
        }
    }

    fn stop_requested(&mut self) -> bool {
        if self.seen >= 50_000 {
            self.stopped_by = Some(FileStop::Entries);
        } else if (self.expired)() {
            self.stopped_by = Some(FileStop::Time);
        }
        if self.stopped_by.is_some() {
            self.truncated = true;
            return true;
        }
        false
    }

    fn visit(&mut self, folder: PendingFolder) {
        let PendingFolder {
            path,
            depth,
            mut rules,
        } = folder;
        // A queued directory or an ancestor may have become a link. The short
        // check-to-read race remains accepted for owner-only name discovery.
        if !path.starts_with(self.root)
            || path.canonicalize().as_deref().ok() != Some(path.as_path())
        {
            self.truncated = true;
            return;
        }
        let Ok(children) = fs::read_dir(&path) else {
            self.truncated = true;
            return;
        };
        self.extend_rules(&path, &mut rules);
        for child in children {
            if self.stop_requested() {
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
            if ignored(&rules, &path, directory) {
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
                    self.pending.push_back(PendingFolder {
                        path,
                        depth: depth + 1,
                        rules: Arc::clone(&rules),
                    });
                } else {
                    self.truncated = true;
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "session_file_search_test.rs"]
mod tests;
