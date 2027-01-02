use super::MergeResult as Result;
use super::{
    HISTORY, MergeError, Path, PathBuf, TOPOLOGY_A_SHARED_ENTRIES, fs, io, metadata, regular,
    symlinks,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha512};
use std::collections::{BTreeMap, HashSet};
use std::os::unix::fs::MetadataExt;

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq, Clone, Copy)]
pub enum Action {
    Directory,
    CopyToTarget,
    IdenticalSkip,
    StageSidecar,
    MergeHistory,
    AlreadyLinked,
    HistoricalBrainRedirectAlreadyShared,
}
#[derive(Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct MergePlan {
    pub skills_destination: PathBuf,
    pub source_modes: BTreeMap<PathBuf, u32>,
    pub target_history_mode: Option<u32>,
    pub actions: BTreeMap<PathBuf, Action>,
    pub source_sha512: BTreeMap<PathBuf, String>,
    pub target_history: Option<String>,
    pub file_count: usize,
    pub byte_count: u64,
    pub db_count: usize,
    pub wal_count: usize,
    pub target_lines_kept: usize,
    pub source_lines_appended: usize,
    pub source_lines_already_present: usize,
    pub redirects: BTreeMap<PathBuf, PathBuf>,
}
#[derive(Debug, Serialize)]
pub struct Collision {
    pub path: PathBuf,
    pub source: Option<String>,
    pub target: Option<String>,
    pub reason: &'static str,
}
pub(super) fn digest(path: &Path) -> Result<String> {
    if !regular(&fs::symlink_metadata(path)?) {
        return Err(MergeError::UnsafeEntry(path.into()));
    }
    let mut sha = Sha512::new();
    io::copy(&mut fs::File::open(path)?, &mut sha)?;
    Ok(format!("{:x}", sha.finalize()))
}
pub(super) fn history(target: String, source: &str, plan: &mut MergePlan) -> String {
    let seen: HashSet<_> = target.lines().collect();
    plan.target_lines_kept = target.lines().count();
    let mut merged = target.clone();
    for line in source.split_inclusive('\n') {
        if seen.contains(line.trim_end_matches('\n').trim_end_matches('\r')) {
            plan.source_lines_already_present += 1;
            continue;
        }
        if !merged.is_empty() && !merged.ends_with('\n') {
            merged.push('\n');
        }
        merged.push_str(line);
        plan.source_lines_appended += 1;
    }
    merged
}
impl MergePlan {
    pub(super) fn destination(&self, root: &Path, rel: &Path) -> PathBuf {
        match rel.strip_prefix("skills") {
            Ok(rest) if rest.as_os_str().is_empty() => self.skills_destination.clone(),
            Ok(rest) => self.skills_destination.join(rest),
            Err(_) => root.join(rel),
        }
    }
    pub(super) fn output_mode(&self, backup_path: &Path) -> Result<u32> {
        let rel = backup_path.components().skip(1).collect::<PathBuf>();
        if rel == Path::new(HISTORY) {
            return Ok(self
                .target_history_mode
                .or_else(|| self.source_modes.get(&rel).copied())
                .unwrap_or(0o600));
        }
        self.source_modes
            .get(&rel)
            .copied()
            .ok_or(MergeError::Changed(rel))
    }
}
pub(super) fn inspect(source: &Path, target: &Path) -> Result<(MergePlan, String)> {
    let mut plan = MergePlan {
        skills_destination: symlinks::skills_destination(source, target)?,
        ..Default::default()
    };
    let mut collisions = vec![];
    let mut merged = String::new();
    let mut pending: Vec<PathBuf> = TOPOLOGY_A_SHARED_ENTRIES
        .iter()
        .map(PathBuf::from)
        .collect();
    while let Some(rel) = pending.pop() {
        let src = source.join(&rel);
        let dest = plan.destination(target, &rel);
        let from = metadata(&src)?;
        let to = metadata(&dest)?;
        let top = rel.components().count() == 1;
        let is_history = rel == Path::new(HISTORY);
        let linked = from.as_ref().is_some_and(fs::Metadata::is_symlink);
        if linked && !top {
            let link = fs::read_link(&src)?;
            let name = rel.file_name().and_then(|s| s.to_str()).unwrap_or_default();
            if rel.parent() == Some(Path::new("brain"))
                && uuid::Uuid::parse_str(name).is_ok_and(|u| u.to_string() == name)
                && to.is_some_and(|m| m.is_dir())
                && src.canonicalize().is_ok_and(|p| p == dest)
            {
                plan.redirects.insert(rel.clone(), link);
                plan.actions
                    .insert(rel, Action::HistoricalBrainRedirectAlreadyShared);
                continue;
            }
            return Err(MergeError::UnexpectedSymlink {
                path: src,
                target: link,
            });
        }
        if linked && to.is_none() {
            return Err(MergeError::UnsafeEntry(src));
        }
        if linked {
            symlinks::matching(&src, &dest)?;
        }
        let directory = if top {
            !is_history
        } else {
            from.as_ref().is_some_and(fs::Metadata::is_dir)
        };
        if let Some(m) = &from
            && !linked
            && (if directory { !m.is_dir() } else { !regular(m) })
        {
            return Err(MergeError::UnsafeEntry(src));
        }
        let invalid = to
            .as_ref()
            .is_some_and(|m| if directory { !m.is_dir() } else { !regular(m) });
        if invalid {
            collisions.push(Collision {
                path: rel,
                source: None,
                target: None,
                reason: "incompatible target type",
            });
            continue;
        }
        if linked {
            plan.actions.insert(rel, Action::AlreadyLinked);
            continue;
        }
        if directory {
            if from.is_some() {
                for child in fs::read_dir(&src)? {
                    pending.push(rel.join(child?.file_name()));
                }
            }
            plan.actions.insert(rel, Action::Directory);
            continue;
        }
        let hash = if let Some(m) = from {
            let hash = digest(&src)?;
            plan.byte_count += m.len();
            plan.source_modes.insert(rel.clone(), m.mode() & 0o777);
            plan.file_count += 1;
            plan.source_sha512.insert(rel.clone(), hash.clone());
            Some(hash)
        } else {
            None
        };
        if is_history {
            plan.target_history_mode = to.as_ref().map(|m| m.mode() & 0o777);
            let old = if to.is_some() {
                plan.target_history = Some(digest(&dest)?);
                fs::read_to_string(&dest)?
            } else {
                String::new()
            };
            if hash.is_some() || to.is_none() {
                let text = if hash.is_some() {
                    fs::read_to_string(src)?
                } else {
                    String::new()
                };
                merged = history(old, &text, &mut plan);
                plan.actions.insert(rel, Action::MergeHistory);
            } else {
                plan.target_lines_kept = old.lines().count();
                plan.actions.insert(rel, Action::IdenticalSkip);
            }
            continue;
        }
        let ext = rel.extension().and_then(|v| v.to_str());
        if matches!(ext, Some("db-wal" | "db-shm")) {
            if !metadata(&src.with_extension("db"))?.is_some_and(|m| regular(&m)) {
                return Err(MergeError::UnsafeEntry(src));
            }
            plan.actions.insert(rel, Action::StageSidecar);
            continue;
        }
        let mut conflict = false;
        if ext == Some("db") {
            plan.db_count += 1;
            let wal = metadata(&src.with_extension("db-wal"))?.is_some();
            plan.wal_count += usize::from(wal);
            conflict = (wal && to.is_some())
                || metadata(&dest.with_extension("db-wal"))?.is_some()
                || metadata(&dest.with_extension("db-shm"))?.is_some();
        }
        let existing = to.map(|_| digest(&dest)).transpose()?;
        if conflict || existing.is_some() && existing != hash {
            collisions.push(Collision {
                path: rel,
                source: hash,
                target: existing,
                reason: if conflict {
                    "SQLite sidecar conflict"
                } else {
                    "different SHA-512"
                },
            });
        } else {
            plan.actions.insert(
                rel,
                if existing.is_some() {
                    Action::IdenticalSkip
                } else {
                    Action::CopyToTarget
                },
            );
        }
    }
    if !collisions.is_empty() {
        return Err(MergeError::TargetCollisions { collisions });
    }
    Ok((plan, merged))
}
