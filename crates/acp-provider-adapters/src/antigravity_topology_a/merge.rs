use super::MergeResult as Result;
use super::TOPOLOGY_A_SHARED_ENTRIES;
use super::{
    DirBuilderExt, HISTORY, MergeError, MergePlan, Path, PathBuf, canonical_destination,
    create_tree, fs, io, merge_plan, merge_rollback, metadata, new_file, profile_holders,
    switch_guard, symlinks,
};
use merge_plan::{Action, digest, inspect};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    io::Write,
    os::unix::fs::{MetadataExt, PermissionsExt},
};
pub(super) type PrivateEntries = BTreeMap<PathBuf, (u64, u64, fs::FileType)>;
pub(super) fn private_entries(src: &Path) -> Result<PrivateEntries> {
    let mut entries = BTreeMap::new();
    for child in fs::read_dir(src)? {
        let child = child?;
        let key = PathBuf::from(child.file_name());
        if key.to_str().is_some_and(|s| {
            TOPOLOGY_A_SHARED_ENTRIES.contains(&s) || s.starts_with(".topology-a-quarantine-")
        }) {
            continue;
        }
        let m = fs::symlink_metadata(child.path())?;
        entries.insert(key, (m.dev(), m.ino(), m.file_type()));
    }
    Ok(entries)
}
#[derive(Debug, Clone)]
pub struct MergeRequest {
    pub router_root: PathBuf,
    pub profile_home: PathBuf,
    pub shared_app_data_dir: PathBuf,
    pub backup_dir: PathBuf,
    pub operation_id: uuid::Uuid,
    pub mode: MergeMode,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MergeMode {
    DryRun,
    Apply,
}
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct MergeReport {
    pub mode: MergeMode,
    pub backup_dir: PathBuf,
    pub plan: MergePlan,
    pub files: BTreeMap<PathBuf, String>,
    pub preserved_private_entries: Vec<PathBuf>,
}
#[derive(Debug, PartialEq, Eq, Copy, Clone)]
pub(super) enum Step {
    Staged,
    Copied,
    History,
    Linked,
    Verified,
}
pub(super) type MergeFaultHook<'a> = &'a mut dyn FnMut(Step) -> io::Result<()>;
pub async fn merge_profile_to_shared(request: MergeRequest) -> Result<MergeReport> {
    run(request, &mut |_| Ok(())).await
}
fn save(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut file = new_file(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}
fn backup_file(
    report: &mut MergeReport,
    from: &Path,
    rel: PathBuf,
    expected: &str,
    mode: u32,
) -> Result<()> {
    let path = report.backup_dir.join(&rel);
    create_tree(
        path.parent()
            .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?,
    )?;
    let mut output = new_file(&path)?;
    io::copy(&mut fs::File::open(from)?, &mut output)?;
    output.set_permissions(fs::Permissions::from_mode(mode))?;
    output.sync_all()?;
    if digest(&path)? != expected || output.metadata()?.mode() & 0o7777 != mode {
        return Err(MergeError::Changed(path));
    }
    report.files.insert(rel, expected.into());
    Ok(())
}
async fn stage(report: &mut MergeReport, src: &Path, dest: &Path, merged: &str) -> Result<()> {
    let backup = report.backup_dir.clone();
    create_tree(
        backup
            .parent()
            .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?,
    )?;
    fs::DirBuilder::new().mode(0o700).create(&backup)?;
    for part in ["raw", "staged", "replaced"] {
        create_tree(&backup.join(part))?;
    }
    let mut dbs = vec![];
    for (rel, hash) in report.plan.source_sha512.clone() {
        let raw = Path::new("raw").join(&rel);
        let mode = *report
            .plan
            .source_modes
            .get(&rel)
            .ok_or_else(|| MergeError::Changed(rel.clone()))?;
        backup_file(report, &src.join(&rel), raw.clone(), &hash, mode)?;
        if matches!(
            rel.extension().and_then(|s| s.to_str()),
            Some("db" | "db-wal" | "db-shm")
        ) {
            let staged = Path::new("staged").join(&rel);
            backup_file(report, &backup.join(raw), staged.clone(), &hash, 0o600)?;
            if staged.extension().is_some_and(|e| e == "db") {
                dbs.push(staged);
            }
        }
    }
    for rel in dbs {
        let path = backup.join(&rel);
        crate::antigravity_chat_migration::backup::checkpoint(&path)
            .await
            .map_err(|_| MergeError::DatabaseCorrupt(path.clone()))?;
        for ext in ["db-wal", "db-shm"] {
            let sidecar = rel.with_extension(ext);
            if metadata(&backup.join(&sidecar))?.is_some() {
                fs::remove_file(backup.join(&sidecar))?;
            }
            report.files.remove(&sidecar);
        }
        report.files.insert(rel, digest(&path)?);
    }
    if report.plan.actions.get(Path::new(HISTORY)) == Some(&Action::MergeHistory) {
        if let Some(hash) = report.plan.target_history.clone() {
            backup_file(
                report,
                &dest.join(HISTORY),
                "replaced/history.jsonl".into(),
                &hash,
                report
                    .plan
                    .target_history_mode
                    .ok_or_else(|| MergeError::Changed(dest.join(HISTORY)))?,
            )?;
        }
        let path = backup.join("staged/history.jsonl");
        save(&path, merged.as_bytes())?;
        report
            .files
            .insert("staged/history.jsonl".into(), digest(&path)?);
    }
    let temp = backup.join("manifest.tmp");
    let manifest = backup.join("manifest.json");
    save(
        &temp,
        &serde_json::to_vec_pretty(report).map_err(io::Error::other)?,
    )?;
    fs::rename(temp, &manifest)?;
    fs::File::open(&backup)?.sync_all()?;
    let recorded: MergeReport =
        serde_json::from_slice(&fs::read(&manifest)?).map_err(io::Error::other)?;
    if &recorded != report {
        return Err(MergeError::Changed(manifest));
    }
    for (rel, hash) in &recorded.files {
        if digest(&backup.join(rel))? != *hash {
            return Err(MergeError::Changed(rel.clone()));
        }
    }
    Ok(())
}
async fn run(req: MergeRequest, hook: MergeFaultHook<'_>) -> Result<MergeReport> {
    let (src, dest) = symlinks::roots(&req.profile_home, &req.shared_app_data_dir)?;
    let home = req.profile_home.canonicalize()?;
    if !src.is_dir() || req.operation_id.get_version_num() != 7 || !req.router_root.is_absolute() {
        return Err(MergeError::UnsafeEntry(src));
    }
    let backup = canonical_destination(&req.backup_dir)?;
    if backup.starts_with(&src) || backup.starts_with(&dest) {
        return Err(MergeError::UnsafeBackupPath(backup));
    }
    if req.mode == MergeMode::Apply && metadata(&backup)?.is_some() {
        return Err(MergeError::BackupAlreadyExists(backup));
    }
    switch_guard::check(&req.router_root).await?;
    profile_holders::check(&home, &dest.join(HISTORY))?;
    let (plan, merged) = inspect(&src, &dest)?;
    if backup.starts_with(&plan.skills_destination) {
        return Err(MergeError::UnsafeBackupPath(backup));
    }
    let private = private_entries(&src)?;
    let mut report = MergeReport {
        mode: req.mode,
        backup_dir: backup,
        plan,
        files: BTreeMap::new(),
        preserved_private_entries: private.keys().cloned().collect(),
    };
    if req.mode == MergeMode::Apply {
        stage(&mut report, &src, &dest, &merged).await?;
        hook(Step::Staged)?;
        if inspect(&src, &dest)?.0 != report.plan {
            return Err(MergeError::Changed(src));
        }
        switch_guard::check(&req.router_root).await?;
        profile_holders::check(&home, &dest.join(HISTORY))?;
        merge_rollback::apply(&src, &dest, &report, req.operation_id, hook, &private)?;
    }
    Ok(report)
}
#[cfg(test)]
#[path = "merge_test.rs"]
mod tests;
