use super::backup::{copy_new, digest, ensure_dir, sync_dir};
use super::{
    ChatMigration, Error, MoveJournal, Path, PathBuf, Result, check_tree, exists, fs, text,
};
use std::os::unix::fs::symlink;
use uuid::Uuid;

fn unlink_expected(link: &Path, expected: &Path) -> Result<()> {
    if fs::read_link(link)? != expected {
        return Err(Error::UnsafeProfilePath);
    }
    fs::remove_file(link)?;
    Ok(())
}

impl ChatMigration {
    fn quarantine(&self, path: &Path) -> Result<PathBuf> {
        Ok(PathBuf::from(format!(
            "{}.moved-{}",
            text(path)?,
            self.operation
        )))
    }

    fn validate_journal(&self, journal: &MoveJournal) -> Result<()> {
        self.verify(journal)?;
        let a = self.home(self.source)?;
        if self.is_shared_topology_a_pair()? != (journal == &MoveJournal::default()) {
            return Err(Error::UnsafeProfilePath);
        }
        let db = self.db_name();
        for path in journal
            .created_in_target
            .iter()
            .chain(&journal.quarantined_source)
            .chain(&journal.replaced_target_annotations)
        {
            if path != &db
                && path != &format!("{db}-wal")
                && path != &format!("{db}-shm")
                && path != &self.brain()
                && !(path.starts_with(&format!("annotations/{}", self.chat))
                    && path.matches('/').count() == 1
                    && !path.contains(".moved-"))
            {
                return Err(Error::UnsafeProfilePath);
            }
        }
        if journal
            .prior_target_brain_symlink
            .as_ref()
            .is_some_and(|old| Path::new(old) != a.join(self.brain()))
        {
            return Err(Error::UnsafeProfilePath);
        }
        for (id, old) in &journal.repointed_symlinks {
            self.historical_link(id)?;
            if Path::new(old) != a.join(self.brain()) {
                return Err(Error::UnsafeProfilePath);
            }
        }
        Ok(())
    }

    fn historical_link(&self, id: &str) -> Result<PathBuf> {
        let id = Uuid::parse_str(id).map_err(|_| Error::UnsafeProfilePath)?;
        if id == self.target || id == self.source {
            return Err(Error::UnsafeProfilePath);
        }
        let home = self.homes.get(&id).ok_or(Error::UnsafeProfilePath)?;
        if self.validate_home(home)?.is_some() {
            return Err(Error::UnsafeProfilePath);
        }
        Ok(home.join(self.brain()))
    }

    pub fn move_chat(&self, journal: &MoveJournal) -> Result<()> {
        self.validate_journal(journal)?;
        if &self.preflight()? != journal {
            return Err(Error::TargetCollision);
        }
        if journal == &MoveJournal::default() {
            return Ok(());
        }
        let a = self.home(self.source)?;
        let b = self.home(self.target)?;
        let backup = self.backup_dir();
        for name in &journal.quarantined_source {
            let path = a.join(name);
            if exists(&self.quarantine(&path)?)? {
                return Err(Error::TargetCollision);
            }
            if path.is_file() && digest(&path)? != digest(&backup.join("raw").join(name))? {
                return Err(Error::BackupFailed);
            }
        }
        for name in &journal.replaced_target_annotations {
            let path = b.join(name);
            if exists(&self.quarantine(&path)?)? {
                return Err(Error::TargetCollision);
            }
        }
        for name in &journal.quarantined_source {
            let path = a.join(name);
            fs::rename(&path, self.quarantine(&path)?)?;
        }
        for name in &journal.replaced_target_annotations {
            let path = b.join(name);
            fs::rename(&path, self.quarantine(&path)?)?;
        }
        let brain = self.brain();
        if journal.prior_target_brain_symlink.is_some() {
            unlink_expected(&b.join(&brain), &a.join(&brain))?;
        }
        for name in &journal.created_in_target {
            let dest = b.join(name);
            let parent = dest.parent().ok_or(Error::UnsafeProfilePath)?;
            ensure_dir(parent)?;
            let kind = if name == &self.db_name() {
                "staged"
            } else {
                "raw"
            };
            copy_new(&backup.join(kind).join(name), &dest)?;
            sync_dir(parent)?;
        }
        if journal.created_in_target.contains(&brain) {
            symlink(b.join(&brain), a.join(&brain))?;
            for (id, _) in &journal.repointed_symlinks {
                let link = self.historical_link(id)?;
                unlink_expected(&link, &a.join(&brain))?;
                symlink(b.join(&brain), &link)?;
                sync_dir(link.parent().ok_or(Error::UnsafeProfilePath)?)?;
            }
        }
        for dir in ["conversations", "brain", "annotations"] {
            if a.join(dir).is_dir() {
                sync_dir(&a.join(dir))?;
            }
        }
        Ok(())
    }

    pub fn finish_committed_move(&self, journal: &MoveJournal) -> Result<()> {
        self.validate_journal(journal)?;
        let home = self.home(self.source)?;
        for suffix in ["-wal", "-shm"] {
            let name = format!("{}{suffix}", self.db_name());
            if !journal.quarantined_source.contains(&name) {
                continue;
            }
            let saved = self.quarantine(&home.join(&name))?;
            if exists(&saved)? {
                check_tree(&saved)?;
                if digest(&saved)? != digest(&self.backup_dir().join("raw").join(&name))? {
                    return Err(Error::BackupFailed);
                }
                fs::remove_file(saved)?;
            }
        }
        self.retain_recent_backups()
    }

    pub fn rollback(&self, journal: &MoveJournal) -> Result<()> {
        self.validate_journal(journal)?;
        if journal == &MoveJournal::default() {
            return Ok(());
        }
        let a = self.home(self.source)?;
        let b = self.home(self.target)?;
        let brain = self.brain();
        let source = a.join(&brain);
        let target = b.join(&brain);
        for (id, _) in &journal.repointed_symlinks {
            let link = self.historical_link(id)?;
            if exists(&link)? && fs::read_link(&link)? != source {
                unlink_expected(&link, &target)?;
            }
            if !exists(&link)? {
                symlink(&source, &link)?;
            }
        }
        if source.is_symlink() {
            unlink_expected(&source, &target)?;
        }
        // An intact source without quarantine may mean the move never started or
        // that this entry was already restored by a prior rollback attempt.
        for name in &journal.created_in_target {
            if !exists(&self.quarantine(&a.join(name))?)? {
                continue;
            }
            let path = b.join(name);
            if name == &self.db_name() {
                for suffix in ["-wal", "-shm"] {
                    let sidecar = b.join(format!("{name}{suffix}"));
                    if exists(&sidecar)? {
                        check_tree(&sidecar)?;
                        fs::remove_file(sidecar)?;
                    }
                }
            }
            if !exists(&path)? || (name == &brain && path.is_symlink()) {
                continue;
            }
            if journal.replaced_target_annotations.contains(name)
                && !exists(&self.quarantine(&path)?)?
            {
                continue;
            }
            check_tree(&path)?;
            if name == &brain {
                fs::remove_dir_all(&path)?;
            } else {
                fs::remove_file(&path)?;
            }
        }
        for (home, names) in [
            (b, &journal.replaced_target_annotations),
            (a, &journal.quarantined_source),
        ] {
            for name in names {
                let path = home.join(name);
                let saved = self.quarantine(&path)?;
                if exists(&saved)? {
                    check_tree(&saved)?;
                    if exists(&path)? {
                        return Err(Error::TargetCollision);
                    }
                    fs::rename(saved, &path)?;
                } else if !exists(&path)? {
                    let area = if home == a { "raw" } else { "replaced" };
                    copy_new(&self.backup_dir().join(area).join(name), &path)?;
                }
                sync_dir(path.parent().ok_or(Error::UnsafeProfilePath)?)?;
            }
        }
        if journal.prior_target_brain_symlink.is_some() {
            if !exists(&target)? {
                symlink(&source, &target)?;
            }
            if fs::read_link(target)? != source {
                return Err(Error::UnsafeProfilePath);
            }
        }
        Ok(())
    }
}
