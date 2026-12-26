use crate::GrokAdapterError as Error;
use rustix::fs::{self, Mode, OFlags};
use std::{
    fs::File,
    os::unix::fs::MetadataExt,
    path::{Component, Path, PathBuf},
};
use switchboard_account_contracts::{
    AccountDirectoryLockPort, AccountHarnessKind, AccountProfile, AccountProfileId,
    AdapterPortError,
};
use switchboard_credential_custody::ensure_private_child;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GrokProfileHome {
    pub(crate) profile_id: AccountProfileId,
    root: PathBuf,
    pub(crate) read_only_skill_roots: Vec<PathBuf>,
    socket: PathBuf,
}
impl GrokProfileHome {
    pub fn root(&self) -> &Path {
        &self.root
    }
    pub fn profile_id(&self) -> AccountProfileId {
        self.profile_id
    }
    pub fn xdg_config(&self) -> PathBuf {
        self.root.join("xdg-config")
    }
    pub fn skills_dir(&self) -> PathBuf {
        self.root.join("skills")
    }
    pub fn skill_roots(&self) -> Vec<PathBuf> {
        vec![self.skills_dir()]
    }
    pub fn xdg_data(&self) -> PathBuf {
        self.root.join("xdg-data")
    }
    pub fn leader_socket(&self) -> PathBuf {
        self.socket.clone()
    }
}
#[derive(Clone)]
pub struct GrokProfileHomeManager {
    root: PathBuf,
    ambient_home: PathBuf,
}
use switchboard_account_contracts::{ProjectionReport, ProjectionState, WorkspaceSkillBundle};
use switchboard_workspace_extensions::skill_projection;

impl GrokProfileHomeManager {
    fn projection_root(&self, profile: &AccountProfile) -> Result<PathBuf, AdapterPortError> {
        if profile.harness != AccountHarnessKind::GrokBuild {
            return Err(AdapterPortError::NotSupported);
        }
        Ok(self
            .root
            .join("harness-profiles/grok")
            .join(String::from(profile.profile_id))
            .join("skills"))
    }

    pub fn apply_workspace_skill_bundle(
        &self,
        profile: &AccountProfile,
        bundle: &WorkspaceSkillBundle,
    ) -> Result<ProjectionReport, AdapterPortError> {
        let root = self.projection_root(profile)?;
        Ok(skill_projection::apply_to_profile(&root, bundle, || {
            self.prepare_profile_home(profile).map(drop)
        })
        .unwrap_or(ProjectionReport {
            state: ProjectionState::Failed,
            revision: bundle.revision,
            observed_digest: None,
        }))
    }

    pub fn inspect_workspace_skill_projection(
        &self,
        profile: &AccountProfile,
        revision: u64,
        digest: &str,
    ) -> Result<ProjectionReport, AdapterPortError> {
        let root = self.projection_root(profile)?;
        if !skill_projection::valid_skill_digest(digest) {
            return Err(AdapterPortError::NotSupported);
        }
        Ok(
            skill_projection::inspect_workspace_skill_projection(&root, revision, digest)
                .unwrap_or(ProjectionReport {
                    state: ProjectionState::Failed,
                    revision,
                    observed_digest: None,
                }),
        )
    }

    pub fn new(root: &Path, ambient: &Path) -> Result<Self, Error> {
        if !root.is_absolute()
            || !ambient.is_absolute()
            || root
                .components()
                .any(|part| matches!(part, Component::ParentDir))
        {
            return Err(Error::UnsafeDirectory);
        }
        let canonical = root.canonicalize().map_err(|_| Error::UnsafeDirectory)?;
        let ambient = ambient.canonicalize().map_err(|_| Error::UnsafeDirectory)?;
        if canonical != root
            || ambient.starts_with(root)
            || root.starts_with(ambient.join(".grok"))
            || ambient.starts_with(root.join("harness-profiles"))
        {
            return Err(Error::UnsafeDirectory);
        }
        Ok(Self {
            root: canonical,
            ambient_home: ambient,
        })
    }
    fn open_home(&self, p: &AccountProfile) -> Result<(GrokProfileHome, File), Error> {
        if p.harness != AccountHarnessKind::GrokBuild {
            return Err(Error::OutsideScope);
        }
        let id = String::from(p.profile_id);
        let root = self.root.join("harness-profiles/grok").join(&id);
        let digest = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA512, id.as_bytes());
        let prefix = digest
            .as_ref()
            .first_chunk::<8>()
            .ok_or(Error::UnsafeDirectory)?;
        let name = format!("g-{:016x}.sock", u64::from_be_bytes(*prefix));
        let socket = self.root.join("s").join(&name);
        if socket.as_os_str().len() + ".daemon".len() > 103 {
            return Err(Error::SocketPathTooLong);
        }
        let base = File::from(
            fs::open(
                &self.root,
                OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::RDONLY | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(|_| Error::UnsafeDirectory)?,
        );
        let metadata = base.metadata().map_err(|_| Error::UnsafeDirectory)?;
        if metadata.uid() != rustix::process::geteuid().as_raw()
            || metadata.mode() & 0o022 != 0
            || self
                .root
                .canonicalize()
                .map_err(|_| Error::UnsafeDirectory)?
                != self.root
        {
            return Err(Error::UnsafeDirectory);
        }
        let sockets = ensure_private_child(&base, "s").map_err(|_| Error::UnsafeDirectory)?;
        let mut parent = base;
        for name in ["harness-profiles", "grok", &id] {
            parent = ensure_private_child(&parent, name).map_err(|_| Error::UnsafeDirectory)?;
        }
        for name in ["xdg-config", "xdg-data"] {
            ensure_private_child(&parent, name).map_err(|_| Error::UnsafeDirectory)?;
        }
        for name in [name.as_str(), &format!("{name}.daemon")] {
            match fs::statat(&sockets, name, fs::AtFlags::SYMLINK_NOFOLLOW) {
                Err(rustix::io::Errno::NOENT) => {}
                Ok(meta)
                    if fs::FileType::from_raw_mode(meta.st_mode) == fs::FileType::Socket
                        && meta.st_uid == metadata.uid() => {}
                _ => return Err(Error::UnsafeDirectory),
            }
        }

        let mut home = GrokProfileHome {
            root,
            socket,
            profile_id: p.profile_id,
            read_only_skill_roots: Vec::new(),
        };
        home.read_only_skill_roots = home.skill_roots();
        for path in &home.read_only_skill_roots {
            std::fs::create_dir_all(path).map_err(|_| Error::UnsafeDirectory)?;
        }
        let shared = self.ambient_home.join(".agents/skills");
        if shared.is_dir() {
            home.read_only_skill_roots.push(shared);
        }
        Ok((home, parent))
    }
    pub fn profile_skill_read_only_roots(
        &self,
        profile: &AccountProfile,
    ) -> Result<Vec<PathBuf>, Error> {
        Ok(self.prepare_profile_home(profile)?.read_only_skill_roots)
    }
    pub fn prepare_profile_home(&self, p: &AccountProfile) -> Result<GrokProfileHome, Error> {
        self.open_home(p).map(|(home, _)| home)
    }
    pub(crate) fn lock_home(&self, p: &AccountProfile) -> Result<(GrokProfileHome, File), Error> {
        let (home, dir) = self.open_home(p)?;
        fs::flock(&dir, fs::FlockOperation::NonBlockingLockExclusive).map_err(|_| Error::Locked)?;
        Ok((home, dir))
    }
}
impl AccountDirectoryLockPort for GrokProfileHomeManager {
    type Guard = File;
    async fn lock_directory(&self, p: &AccountProfile) -> Result<File, AdapterPortError> {
        Ok(self.lock_home(p)?.1)
    }
}

#[cfg(test)]
#[path = "profile_directory_test.rs"]
mod tests;
