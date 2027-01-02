use super::{
    ChatMigration, Error, MoveJournal, Path, Result, check_tree, checked_directory, exists, fs,
    text,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha512};
use sqlx::Connection;
use std::{
    io::Write,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::PathBuf,
};

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Manifest {
    schema_version: u8,
    switch_id: String,
    session_id: String,
    from_account_id: String,
    to_account_id: String,
    created_at_ms: i64,
    files: Vec<FileDigest>,
    journal: MoveJournal,
}

/// Only the operation that successfully created a staging directory may discard it.
struct PartialBackup<'a>(Option<&'a Path>);
impl Drop for PartialBackup<'_> {
    fn drop(&mut self) {
        if let Some(path) = self.0 {
            let _ = fs::remove_dir_all(path);
        }
    }
}

impl ChatMigration {
    /// Prune only recognized, fully verified snapshots of this exact chat after terminal settlement.
    pub fn retain_recent_backups(&self) -> Result<()> {
        let current = self.checked_backup()?;
        let parent = current.parent().ok_or(Error::UnsafeProfilePath)?;
        let mut backups = Vec::new();
        for entry in fs::read_dir(parent)? {
            let entry = entry?;
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let path = entry.path();
            let name = entry.file_name();
            if let Some(partial) = name
                .to_str()
                .and_then(|n| n.strip_prefix('.'))
                .and_then(|n| n.strip_suffix(".partial"))
            {
                if partial != self.operation.to_string() {
                    check_tree(&path)?;
                    fs::remove_dir_all(&path)?;
                }
                continue;
            }
            let Ok(id) = uuid::Uuid::parse_str(&entry.file_name().to_string_lossy()) else {
                continue;
            };
            if id.get_version_num() != 7 || id.to_string() != entry.file_name().to_string_lossy() {
                continue;
            }
            let metadata = path.join("manifest.json");
            if !exists(&metadata)? || !fs::symlink_metadata(&metadata)?.is_file() {
                continue;
            }
            let Ok(manifest) = serde_json::from_slice::<Manifest>(&fs::read(metadata)?) else {
                continue;
            };
            if manifest.session_id == self.chat
                && manifest.schema_version == 1
                && manifest.switch_id == id.to_string()
            {
                backups.push((manifest.created_at_ms, id, path));
            }
        }
        backups.sort();
        let remove = backups.len().saturating_sub(5);
        for (_, _, dir) in backups
            .into_iter()
            .filter(|(_, _, path)| path != &current)
            .take(remove)
        {
            check_tree(&dir)?;
            let manifest: Manifest = serde_json::from_slice(&fs::read(dir.join("manifest.json"))?)
                .map_err(|_| Error::BackupFailed)?;
            if inventory(&dir)? != manifest.files {
                return Err(Error::BackupFailed);
            }
            fs::remove_dir_all(dir)?;
        }
        sync_dir(parent)
    }
}

#[derive(Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
struct FileDigest {
    path: String,
    sha512: String,
}

pub(super) fn ensure_dir(path: &Path) -> Result<()> {
    if !exists(path)? {
        fs::DirBuilder::new().mode(0o700).create(path)?;
    }
    checked_directory(path)
}

pub(super) fn sync_dir(path: &Path) -> Result<()> {
    fs::File::open(path)?.sync_all()?;
    Ok(())
}

pub(super) fn digest(path: &Path) -> Result<String> {
    let mut hash = Sha512::new();
    std::io::copy(&mut fs::File::open(path)?, &mut hash)?;
    Ok(format!("{:x}", hash.finalize()))
}

pub(super) fn copy_new(from: &Path, to: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(from)?;
    if meta.is_dir() {
        fs::DirBuilder::new().mode(0o700).create(to)?;
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            copy_new(&entry.path(), &to.join(entry.file_name()))?;
        }
        sync_dir(to)?;
    } else if meta.is_file() {
        let mut file = fs::OpenOptions::new()
            .mode(0o600)
            .create_new(true)
            .write(true)
            .open(to)?;
        std::io::copy(&mut fs::File::open(from)?, &mut file)?;
        file.sync_all()?;
        if digest(from)? != digest(to)? {
            return Err(Error::BackupFailed);
        }
    } else {
        return Err(Error::UnsafeProfilePath);
    }
    Ok(())
}

fn collect(root: &Path, path: &Path, files: &mut Vec<FileDigest>) -> Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if meta.is_dir() {
        for entry in fs::read_dir(path)? {
            collect(root, &entry?.path(), files)?;
        }
        sync_dir(path)?;
    } else if meta.is_file() {
        files.push(FileDigest {
            path: text(
                path.strip_prefix(root)
                    .map_err(|_| Error::UnsafeProfilePath)?,
            )?,
            sha512: digest(path)?,
        });
    } else {
        return Err(Error::UnsafeProfilePath);
    }
    Ok(())
}

fn inventory(dir: &Path) -> Result<Vec<FileDigest>> {
    let mut files = Vec::new();
    for data in ["raw", "staged", "replaced"] {
        collect(dir, &dir.join(data), &mut files)?;
    }
    files.sort();
    Ok(files)
}

pub(crate) async fn checkpoint(db: &Path) -> Result<()> {
    let mut connection = sqlx::SqliteConnection::connect_with(
        &sqlx::sqlite::SqliteConnectOptions::new()
            .filename(db)
            .create_if_missing(false),
    )
    .await
    .map_err(|_| Error::DatabaseCorrupt)?;
    let (busy, _, _): (i64, i64, i64) = sqlx::query_as("PRAGMA wal_checkpoint(TRUNCATE)")
        .fetch_one(&mut connection)
        .await
        .map_err(|_| Error::DatabaseCorrupt)?;
    let rows: Vec<String> = sqlx::query_scalar("PRAGMA integrity_check")
        .fetch_all(&mut connection)
        .await
        .map_err(|_| Error::DatabaseCorrupt)?;
    connection
        .close()
        .await
        .map_err(|_| Error::DatabaseCorrupt)?;
    let wal = PathBuf::from(format!("{}-wal", text(db)?));
    if busy != 0 || rows != ["ok"] || (exists(&wal)? && fs::metadata(wal)?.len() != 0) {
        return Err(Error::DatabaseCorrupt);
    }
    fs::File::open(db)?.sync_all()?;
    Ok(())
}

impl ChatMigration {
    fn checked_backup(&self) -> Result<PathBuf> {
        let mut path = self.root.clone();
        for part in [
            "backups",
            "session-account-switch",
            &self.chat,
            &self.operation.to_string(),
        ] {
            path.push(part);
            checked_directory(&path)?;
        }
        Ok(path)
    }

    pub async fn backup(&self, created_at_ms: i64) -> Result<MoveJournal> {
        let journal = self.preflight()?;
        let mut parent = self.root.clone();
        for part in ["backups", "session-account-switch", &self.chat] {
            parent.push(part);
            ensure_dir(&parent)?;
        }
        let dir = parent.join(format!(".{}.partial", self.operation));
        if exists(&self.backup_dir())? {
            return Err(Error::BackupFailed);
        }
        fs::DirBuilder::new().mode(0o700).create(&dir)?;
        let mut partial = PartialBackup(Some(&dir));
        for part in [
            "raw",
            "raw/conversations",
            "raw/brain",
            "raw/annotations",
            "staged",
            "staged/conversations",
            "replaced",
            "replaced/annotations",
        ] {
            ensure_dir(&dir.join(part))?;
        }
        let mut paths = journal.quarantined_source.clone();
        if self.is_shared_topology_a_pair()? {
            for suffix in ["", "-wal", "-shm"] {
                let name = format!("{}{suffix}", self.db_name());
                if suffix.is_empty() || exists(&self.home(self.source)?.join(&name))? {
                    paths.push(name);
                }
            }
        }
        for path in &paths {
            let copy = dir.join("raw").join(path);
            copy_new(&self.home(self.source)?.join(path), &copy)?;
            if path.starts_with("conversations/") {
                copy_new(&copy, &dir.join("staged").join(path))?;
            }
        }
        for path in &journal.replaced_target_annotations {
            copy_new(
                &self.home(self.target)?.join(path),
                &dir.join("replaced").join(path),
            )?;
        }
        checkpoint(&dir.join("staged").join(self.db_name())).await?;
        let manifest = Manifest {
            schema_version: 1,
            switch_id: self.operation.to_string(),
            session_id: self.chat.clone(),
            from_account_id: self.source.to_string(),
            to_account_id: self.target.to_string(),
            created_at_ms,
            files: inventory(&dir)?,
            journal: journal.clone(),
        };
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(dir.join("manifest.tmp"))?;
        file.write_all(&serde_json::to_vec(&manifest).map_err(|_| Error::BackupFailed)?)?;
        file.sync_all()?;
        fs::rename(dir.join("manifest.tmp"), dir.join("manifest.json"))?;
        sync_dir(&dir)?;
        fs::rename(&dir, self.backup_dir())?;
        partial.0 = None;
        sync_dir(&parent)?;
        self.verify(&journal)?;
        Ok(journal)
    }

    pub fn verify(&self, journal: &MoveJournal) -> Result<()> {
        let dir = self.checked_backup()?;
        check_tree(&dir)?;
        let manifest: Manifest = serde_json::from_slice(&fs::read(dir.join("manifest.json"))?)
            .map_err(|_| Error::BackupFailed)?;
        if manifest.schema_version != 1
            || manifest.switch_id != self.operation.to_string()
            || manifest.session_id != self.chat
            || manifest.from_account_id != self.source.to_string()
            || manifest.to_account_id != self.target.to_string()
            || &manifest.journal != journal
            || manifest.files != inventory(&dir)?
        {
            return Err(Error::BackupFailed);
        }
        Ok(())
    }
}
