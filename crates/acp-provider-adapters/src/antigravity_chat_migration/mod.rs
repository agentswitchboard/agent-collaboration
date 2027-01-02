//! Single-chat filesystem operations. Callers must quiesce the corresponding door first.
pub(crate) mod backup;
pub mod holders;
mod movement;

use crate::antigravity_profile_adapter::managed_profile_home;
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Component, Path, PathBuf},
};
use switchboard_session_account_switch::journal::MoveJournal;
use uuid::Uuid;

#[derive(Debug, thiserror::Error)]
pub enum MigrationError {
    #[error("A chat path is outside its managed profile.")]
    UnsafeProfilePath,
    #[error("This chat already exists in the destination profile.")]
    TargetCollision,
    #[error("This chat has an unrecognized artifact.")]
    UnknownChatArtifact,
    #[error("Shared media cannot be moved with one chat.")]
    UnsupportedMediaCasFiles,
    #[error("The staged database did not pass its integrity check.")]
    DatabaseCorrupt,
    #[error("The chat backup could not be verified.")]
    BackupFailed,
    #[error("A filesystem operation could not be completed.")]
    File(#[from] io::Error),
}
type Result<T> = std::result::Result<T, MigrationError>;
use MigrationError as Error;

#[derive(Clone, Debug)]
pub struct ChatMigration {
    expected_shared_app_data_dir: Option<PathBuf>,
    homes: BTreeMap<Uuid, PathBuf>,
    source: Uuid,
    target: Uuid,
    chat: String,
    operation: Uuid,
    root: PathBuf,
}

fn exists(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

fn checked_directory(path: &Path) -> Result<()> {
    if exists(path)? && !fs::symlink_metadata(path)?.is_dir() {
        return Err(Error::UnsafeProfilePath);
    }
    Ok(())
}

fn check_tree(path: &Path) -> Result<()> {
    use std::os::unix::fs::MetadataExt;
    let metadata = fs::symlink_metadata(path)?;
    if metadata.is_dir() {
        for entry in fs::read_dir(path)? {
            check_tree(&entry?.path())?;
        }
    } else if !metadata.is_file() || metadata.nlink() != 1 {
        return Err(Error::UnsafeProfilePath);
    }
    Ok(())
}

fn text(path: &Path) -> Result<String> {
    path.to_str()
        .map(str::to_owned)
        .ok_or(Error::UnsafeProfilePath)
}

impl ChatMigration {
    pub fn new(
        root: &Path,
        profiles: &BTreeMap<Uuid, PathBuf>,
        source: Uuid,
        target: Uuid,
        chat: &str,
        operation: Uuid,
    ) -> Result<Self> {
        if source == target
            || operation.get_version_num() != 7
            || !root.is_absolute()
            || !Uuid::parse_str(chat).is_ok_and(|id| id.to_string() == chat)
            || root.components().any(|c| c == Component::ParentDir)
        {
            return Err(Error::UnsafeProfilePath);
        }
        let mut homes = BTreeMap::new();
        for (&account, profile) in profiles {
            let mut dir = managed_profile_home(root, profile)?.ok_or(Error::UnsafeProfilePath)?;
            for component in [".gemini", "antigravity-cli"] {
                dir.push(component);
                checked_directory(&dir)?;
            }
            if homes.values().any(|other| other == &dir) {
                return Err(Error::UnsafeProfilePath);
            }
            homes.insert(account, dir);
        }
        if !homes.contains_key(&source) || !homes.contains_key(&target) {
            return Err(Error::UnsafeProfilePath);
        }
        Ok(Self {
            expected_shared_app_data_dir: None,
            root: root.canonicalize()?,
            homes,
            source,
            target,
            chat: chat.into(),
            operation,
        })
    }

    pub fn with_shared_app_data_dir(mut self, dir: Option<PathBuf>) -> Result<Self> {
        self.expected_shared_app_data_dir = None;
        if let Some(dir) = dir {
            if !dir.is_absolute() || dir.components().any(|part| part == Component::ParentDir) {
                return Err(Error::UnsafeProfilePath);
            }
            // Empty legacy destinations may be awaiting recovery before provisioning.
            if exists(&dir)? {
                checked_directory(&dir)?;
                let root = dir.canonicalize()?;
                if self
                    .homes
                    .values()
                    .any(|home| root.starts_with(home) || home.starts_with(&root))
                {
                    return Err(Error::UnsafeProfilePath);
                }
                self.expected_shared_app_data_dir = Some(root);
            }
        }
        Ok(self)
    }
    fn home(&self, account: Uuid) -> Result<&Path> {
        self.homes
            .get(&account)
            .map(PathBuf::as_path)
            .ok_or(Error::UnsafeProfilePath)
    }

    pub fn database(&self, account: Uuid) -> Result<PathBuf> {
        let home = self.homes.get(&account).ok_or(Error::UnsafeProfilePath)?;
        if let Some(shared) = self.validate_home(home)? {
            return Ok(shared.join(self.db_name()));
        }
        Ok(home.join(self.db_name()))
    }

    fn db_name(&self) -> String {
        format!("conversations/{}.db", self.chat)
    }
    fn brain(&self) -> String {
        format!("brain/{}", self.chat)
    }
    pub fn backup_path(&self) -> PathBuf {
        self.backup_dir()
    }

    fn backup_dir(&self) -> PathBuf {
        self.root
            .join("backups/session-account-switch")
            .join(&self.chat)
            .join(self.operation.to_string())
    }

    fn validate_home(&self, home: &Path) -> Result<Option<PathBuf>> {
        if home.canonicalize()? != home {
            return Err(Error::UnsafeProfilePath);
        }
        let mut root = None;
        let mut linked = 0;
        for sub in ["conversations", "annotations", "brain", "media_cas"] {
            let path = home.join(sub);
            if exists(&path)? && fs::symlink_metadata(&path)?.is_symlink() {
                let target = path.canonicalize().map_err(|_| Error::UnsafeProfilePath)?;
                let parent = target.parent().ok_or(Error::UnsafeProfilePath)?;
                if !target.is_dir()
                    || target != parent.join(sub)
                    || parent == home
                    || self.expected_shared_app_data_dir.as_deref() != Some(parent)
                {
                    return Err(Error::UnsafeProfilePath);
                }
                root = Some(parent.to_owned());
                linked += 1;
            } else {
                checked_directory(&path)?;
            }
        }
        if linked != 0 && linked != 4 {
            return Err(Error::UnsafeProfilePath);
        }
        Ok(root)
    }

    fn is_shared_topology_a_pair(&self) -> Result<bool> {
        let root = self.validate_home(self.home(self.source)?)?;
        if root != self.validate_home(self.home(self.target)?)? {
            return Err(Error::UnsafeProfilePath);
        }
        Ok(root.is_some())
    }

    fn annotations(&self, home: &Path) -> Result<Vec<String>> {
        let mut names = Vec::new();
        let dir = home.join("annotations");
        if exists(&dir)? {
            for entry in fs::read_dir(dir)? {
                let entry = entry?;
                let name = text(Path::new(&entry.file_name()))?;
                if name.starts_with(&self.chat) && !name.contains(".moved-") {
                    if !entry.file_type()?.is_file() {
                        return Err(Error::UnsafeProfilePath);
                    }
                    check_tree(&entry.path())?;
                    names.push(format!("annotations/{name}"));
                }
            }
        }
        names.sort();
        Ok(names)
    }

    pub fn preflight(&self) -> Result<MoveJournal> {
        let a = self.home(self.source)?;
        let b = self.home(self.target)?;
        let shared = self.is_shared_topology_a_pair()?;
        let mut journal = MoveJournal::default();
        for home in [a, b] {
            for item in fs::read_dir(home)? {
                if item?
                    .file_name()
                    .as_encoded_bytes()
                    .starts_with(self.chat.as_bytes())
                {
                    return Err(Error::UnknownChatArtifact);
                }
            }
            let media = home.join("media_cas");
            if !shared && exists(&media)? && fs::read_dir(media)?.next().transpose()?.is_some() {
                return Err(Error::UnsupportedMediaCasFiles);
            }
        }
        let db = self.db_name();
        for name in [db.clone(), format!("{db}-wal"), format!("{db}-shm")] {
            if !shared && exists(&b.join(&name))? {
                if !fs::symlink_metadata(b.join(&name))?.is_file() {
                    return Err(Error::UnsafeProfilePath);
                }
                return Err(Error::TargetCollision);
            }
            let file = a.join(&name);
            if name == db || exists(&file)? {
                if !fs::symlink_metadata(&file)?.is_file() {
                    return Err(Error::UnsafeProfilePath);
                }
                check_tree(&file)?;
                journal.quarantined_source.push(name);
            }
        }
        journal.created_in_target.push(db);
        let brain = self.brain();
        if exists(&a.join(&brain))? {
            checked_directory(&a.join(&brain))?;
            check_tree(&a.join(&brain))?;
            journal.quarantined_source.push(brain.clone());
            journal.created_in_target.push(brain.clone());
        }
        if shared {
            self.annotations(a)?;
            return Ok(MoveJournal::default());
        }
        for (&id, home) in &self.homes {
            if id == self.source || !exists(home)? {
                continue;
            }
            if self.validate_home(home)?.is_some() {
                continue;
            }
            let link = home.join(&brain);
            if !exists(&link)? {
                continue;
            }
            if !fs::symlink_metadata(&link)?.is_symlink() {
                if id == self.target {
                    return Err(Error::TargetCollision);
                }
                continue;
            }
            let prior = fs::read_link(&link)?;
            if prior != a.join(&brain) || !a.join(&brain).is_dir() {
                return Err(Error::UnsafeProfilePath);
            }
            if id == self.target {
                journal.prior_target_brain_symlink = Some(text(&prior)?);
            } else {
                journal
                    .repointed_symlinks
                    .push((id.to_string(), text(&prior)?));
            }
        }
        journal.replaced_target_annotations = self.annotations(b)?;
        let annotations = self.annotations(a)?;
        journal.created_in_target.extend(annotations.clone());
        journal.quarantined_source.extend(annotations);
        journal.repointed_symlinks.sort();
        Ok(journal)
    }
}
