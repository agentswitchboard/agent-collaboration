use super::MergeResult as Result;
use super::{
    DirBuilderExt, HISTORY, MergeError, MergePlan, MergeReport, Path, PathBuf,
    TOPOLOGY_A_SHARED_ENTRIES, fs, io, merge, merge_plan, metadata, new_file, symlinks,
};
use merge::{MergeFaultHook, Step};
use merge_plan::{Action, digest};
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
enum Undo {
    EmptySkills(PathBuf, fs::Permissions),
    Link(PathBuf, PathBuf),
    Moved(PathBuf, PathBuf),
    Directory(PathBuf),
    File(PathBuf),
    History(PathBuf),
}
#[derive(Default)]
struct RollbackTracker(Vec<Undo>);
impl RollbackTracker {
    fn directory(&mut self, path: &Path) -> Result<()> {
        if let Some(m) = metadata(path)? {
            if m.is_dir() {
                return Ok(());
            }
            return Err(MergeError::UnsafeEntry(path.into()));
        }
        self.directory(
            path.parent()
                .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?,
        )?;
        fs::DirBuilder::new().mode(0o700).create(path)?;
        self.0.push(Undo::Directory(path.into()));
        Ok(())
    }
    fn rollback(self, report: &MergeReport) -> Result<()> {
        for undo in self.0.into_iter().rev() {
            match undo {
                Undo::EmptySkills(path, permissions) => {
                    fs::DirBuilder::new().mode(0o700).create(&path)?;
                    fs::set_permissions(path, permissions)?;
                }
                Undo::Link(path, to) => {
                    if fs::read_link(&path)? != to {
                        return Err(MergeError::Changed(path));
                    }
                    fs::remove_file(path)?;
                }
                Undo::Moved(path, old) => {
                    if metadata(&old)?.is_some() {
                        return Err(MergeError::Changed(old));
                    }
                    fs::rename(path, old)?;
                }
                Undo::Directory(path) => fs::remove_dir(path)?,
                Undo::File(path) => fs::remove_file(path)?,
                Undo::History(path) => {
                    let temp = path.with_file_name(format!(".restore-{}", std::process::id()));
                    let mut output = new_file(&temp)?;
                    copy_verified(
                        report,
                        Path::new("replaced/history.jsonl"),
                        &temp,
                        &mut output,
                    )?;
                    fs::rename(temp, path)?;
                }
            }
        }
        Ok(())
    }
}
fn verify(report: &MergeReport, rel: &Path, path: &Path) -> Result<()> {
    if report.files.get(rel) != Some(&digest(path)?)
        || fs::symlink_metadata(path)?.mode() & 0o7777 != report.plan.output_mode(rel)?
    {
        return Err(MergeError::Changed(path.into()));
    }
    Ok(())
}
fn copy_verified(report: &MergeReport, rel: &Path, path: &Path, file: &mut fs::File) -> Result<()> {
    io::copy(&mut fs::File::open(report.backup_dir.join(rel))?, file)?;
    file.set_permissions(fs::Permissions::from_mode(report.plan.output_mode(rel)?))?;
    file.sync_all()?;
    verify(report, rel, path)
}
pub(super) fn apply(
    src: &Path,
    dest: &Path,
    report: &MergeReport,
    id: uuid::Uuid,
    hook: MergeFaultHook<'_>,
    private: &merge::PrivateEntries,
) -> Result<()> {
    let mut tracker = RollbackTracker::default();
    let quarantine = src.join(format!(".topology-a-quarantine-{id}"));
    let result = (|| -> Result<()> {
        tracker.directory(dest)?;
        let skills = dest.join("skills");
        let effective = &report.plan.skills_destination;
        if symlinks::skills_destination(src, dest)? != *effective {
            return Err(MergeError::Changed(skills));
        }
        if *effective != skills {
            if let Some(m) = metadata(&skills)?
                && m.is_dir()
            {
                fs::remove_dir(&skills)?;
                tracker
                    .0
                    .push(Undo::EmptySkills(skills.clone(), m.permissions()));
            }
            if metadata(&skills)?.is_none() {
                symlink(effective, &skills)?;
                tracker
                    .0
                    .push(Undo::Link(skills.clone(), effective.clone()));
            }
        }
        let mut written = vec![];
        for (rel, action) in &report.plan.actions {
            let path = report.plan.destination(dest, rel);
            if *action == Action::Directory
                || (*action == Action::AlreadyLinked && rel != Path::new(HISTORY))
            {
                tracker.directory(&path)?;
            }
            if *action != Action::CopyToTarget {
                continue;
            }
            let area = if rel.extension().is_some_and(|e| e == "db") {
                "staged"
            } else {
                "raw"
            };
            let from = Path::new(area).join(rel);
            let mut output = new_file(&path)?;
            tracker.0.push(Undo::File(path.clone()));
            copy_verified(report, &from, &path, &mut output)?;
            written.push((from, path));
            hook(Step::Copied)?;
        }
        let history = dest.join(HISTORY);
        if report.plan.actions.get(Path::new(HISTORY)) == Some(&Action::MergeHistory) {
            let temp = dest.join(format!(".history-{id}"));
            let mut output = new_file(&temp)?;
            tracker.0.push(Undo::File(temp.clone()));
            let from = PathBuf::from("staged/history.jsonl");
            copy_verified(report, &from, &temp, &mut output)?;
            let undo = if let Some(hash) = &report.plan.target_history {
                if digest(&history)? != *hash {
                    return Err(MergeError::Changed(history));
                }
                Undo::History(history.clone())
            } else {
                if metadata(&history)?.is_some() {
                    return Err(MergeError::Changed(history));
                }
                Undo::File(history.clone())
            };
            fs::rename(temp, &history)?;
            tracker.0.pop();
            tracker.0.push(undo);
            written.push((from, history));
            hook(Step::History)?;
        }
        fs::DirBuilder::new().mode(0o700).create(&quarantine)?;
        tracker.0.push(Undo::Directory(quarantine.clone()));
        for name in TOPOLOGY_A_SHARED_ENTRIES {
            let path = src.join(name);
            let target = dest.join(name);
            if let Some(m) = metadata(&path)? {
                if m.is_symlink() {
                    symlinks::matching(&path, &report.plan.destination(dest, Path::new(name)))?;
                    continue;
                }
                let saved = quarantine.join(name);
                fs::rename(&path, &saved)?;
                tracker.0.push(Undo::Moved(saved, path.clone()));
            }
            symlink(&target, &path)?;
            tracker.0.push(Undo::Link(path, target));
            hook(Step::Linked)?;
        }
        for name in TOPOLOGY_A_SHARED_ENTRIES {
            let target = dest.join(name);
            let expected = report.plan.destination(dest, Path::new(name));
            if src.join(name).canonicalize()? != expected || target.canonicalize()? != expected {
                return Err(MergeError::Changed(target));
            }
        }
        for (from, path) in written {
            verify(report, &from, &path)?;
        }
        for (rel, hash) in &report.plan.source_sha512 {
            let saved = quarantine.join(rel);
            if digest(&saved)? != *hash
                || report.plan.source_modes.get(rel)
                    != Some(&(fs::symlink_metadata(&saved)?.mode() & 0o777))
            {
                return Err(MergeError::Changed(rel.clone()));
            }
            if report.plan.actions.get(rel) == Some(&Action::IdenticalSkip)
                && digest(&report.plan.destination(dest, rel))? != *hash
            {
                return Err(MergeError::Changed(dest.join(rel)));
            }
        }
        verify_quarantine(&quarantine, Path::new(""), &report.plan)?;
        if merge::private_entries(src)? != *private {
            return Err(MergeError::Changed(src.into()));
        }
        hook(Step::Verified)?;
        Ok(())
    })();
    if let Err(error) = result {
        let backup_dir = report.backup_dir.clone();
        return Err(match tracker.rollback(report) {
            Ok(()) => MergeError::RolledBack {
                reason: error.to_string(),
                backup_dir,
            },
            Err(e) => MergeError::RollbackFailed {
                reason: format!("{error}: {e}"),
                backup_dir,
            },
        });
    }
    // Once deletion starts the verified backup is the sole complete recovery copy.
    fs::remove_dir_all(&quarantine).map_err(|e| MergeError::Cleanup {
        path: quarantine,
        reason: e.to_string(),
    })?;
    Ok(())
}

// Refuse to discard a late arrival that wasn't included in the verified backup.
fn verify_quarantine(root: &Path, relative: &Path, plan: &MergePlan) -> Result<()> {
    for child in fs::read_dir(root.join(relative))? {
        let entry = child?;
        let rel = relative.join(entry.file_name());
        let kind = entry.file_type()?;
        match plan.actions.get(&rel) {
            Some(Action::Directory) if kind.is_dir() => verify_quarantine(root, &rel, plan)?,
            Some(Action::HistoricalBrainRedirectAlreadyShared)
                if kind.is_symlink()
                    && plan.redirects.get(&rel) == Some(&fs::read_link(entry.path())?) => {}
            _ if kind.is_file() && plan.source_sha512.contains_key(&rel) => (),
            _ => return Err(MergeError::Changed(entry.path())),
        }
    }
    Ok(())
}
