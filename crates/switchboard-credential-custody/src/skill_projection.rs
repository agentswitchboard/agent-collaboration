//! Publish only declarative documentation in a private, managed namespace.
//! A projected report attests to disk bytes, not native CLI discovery.
mod directories;
mod tree;

pub use directories::{SkillRootError, check_skill_root_location, resolve_profile_skill_roots};
use directories::{child, private_root, verify_file};
use rustix::fs::{self, FileType, FlockOperation, Mode, OFlags};
use std::{fs::File, path::Path};
use switchboard_account_contracts::{
    ProjectionReport, ProjectionState, SkillBundleValidationError, WorkspaceSkillBundle,
    WorkspaceSkillSpec, canonical_skill_bundle_bytes,
};
use tree::{Step, kind, read_digest, remove_tree};
const MANAGED: &str = "switchboard.managed";
const LOCK: &str = ".switchboard.managed.lock";
const STAGING: &str = ".switchboard.managed.staging.";
const OLD: &str = ".switchboard.managed.old.";

#[derive(Debug, thiserror::Error)]
pub enum SkillProjectionError {
    #[error(transparent)]
    InvalidBundle(#[from] SkillBundleValidationError),
    #[error("skill bundle digest mismatch")]
    DigestMismatch,
    #[error(transparent)]
    Root(#[from] SkillRootError),
    #[error("unsafe workspace skill tree")]
    UnsafeTree,
    #[error("skill projection I/O failed")]
    Io(#[from] std::io::Error),
    #[error("could not allocate a unique staging name")]
    Staging,
}
use SkillProjectionError as Error;

impl From<rustix::io::Errno> for Error {
    fn from(value: rustix::io::Errno) -> Self {
        Self::Io(value.into())
    }
}

pub fn workspace_skill_bundle_digest(skills: &[WorkspaceSkillSpec]) -> Result<String, Error> {
    let bytes = canonical_skill_bundle_bytes(skills)?;
    Ok(crate::sealed_envelope::digest_prefix(
        &bytes,
        aws_lc_rs::digest::SHA512.output_len(),
    ))
}

pub fn valid_skill_digest(value: &str) -> bool {
    value.len() == 128
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

pub fn verify_workspace_skill_bundle(bundle: &WorkspaceSkillBundle) -> Result<(), Error> {
    if workspace_skill_bundle_digest(&bundle.skills)? != bundle.expected_digest {
        return Err(Error::DigestMismatch);
    }
    Ok(())
}

fn existing_digest(root: &File) -> Result<Option<String>, Error> {
    read_digest(&child(root, MANAGED)?)
}

fn inspect(root: &File, revision: u64, expected: &str) -> Result<ProjectionReport, Error> {
    if kind(root, MANAGED)?.is_none() {
        return Ok(ProjectionReport {
            state: ProjectionState::Unprojected,
            revision,
            observed_digest: None,
        });
    }
    let observed_digest = match existing_digest(root) {
        Ok(digest) => digest,
        Err(Error::UnsafeTree) => None,
        Err(e) => return Err(e),
    };
    let state = if observed_digest.as_deref() == Some(expected) {
        ProjectionState::Projected
    } else {
        ProjectionState::DriftDetected
    };
    Ok(ProjectionReport {
        state,
        revision,
        observed_digest,
    })
}

/// Read freshly through a shared directory lock. Inspection creates no files.
pub fn inspect_workspace_skill_projection(
    skills_root: &Path,
    expected_revision: u64,
    expected_digest: &str,
) -> Result<ProjectionReport, Error> {
    let root = private_root(skills_root)?;
    fs::flock(&root, FlockOperation::LockShared)?;
    inspect(&root, expected_revision, expected_digest)
}

fn lock_file(root: &File, step: &mut Step<'_>) -> Result<File, Error> {
    let mut flags = OFlags::RDWR | OFlags::NONBLOCK | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    match kind(root, LOCK)? {
        None => flags |= OFlags::CREATE | OFlags::EXCL,
        Some(FileType::RegularFile) => {}
        _ => return Err(Error::UnsafeTree),
    }
    let file = File::from(fs::openat(root, LOCK, flags, Mode::from_raw_mode(0o600))?);
    if flags.contains(OFlags::CREATE) {
        step()?;
    }
    verify_file(&file)?;
    fs::flock(&file, FlockOperation::LockExclusive)?;
    verify_file(&file)?;
    Ok(file)
}

// Only exact, projector-issued UUIDv7 names are reserved. A similarly
// prefixed manual directory is outside our ownership.
fn interrupted(root: &File) -> Result<Vec<String>, Error> {
    let mut names = Vec::new();
    for entry in fs::Dir::read_from(root)? {
        let entry = entry?;
        let Ok(name) = entry.file_name().to_str() else {
            continue;
        };
        if name
            .strip_prefix(STAGING)
            .or_else(|| name.strip_prefix(OLD))
            .and_then(crate::custody_backend::canonical_uuid)
            .is_some()
        {
            read_digest(&child(root, name)?)?;
            names.push(name.to_owned());
        }
    }
    names.sort_unstable();
    Ok(names)
}

/// Validate the target and payload before provisioning a new profile. Existing
/// skill roots need no provisioning, including when a managed child is unsafe.
pub fn apply_to_profile<E>(
    root: &Path,
    bundle: &WorkspaceSkillBundle,
    prepare: impl FnOnce() -> Result<(), E>,
) -> Result<ProjectionReport, Error> {
    verify_workspace_skill_bundle(bundle)?;
    check_skill_root_location(root)?;
    if !root.try_exists()? {
        prepare().map_err(|_| Error::UnsafeTree)?;
    }
    apply_workspace_skill_bundle(root, bundle)
}

pub fn apply_workspace_skill_bundle(
    skills_root: &Path,
    bundle: &WorkspaceSkillBundle,
) -> Result<ProjectionReport, Error> {
    publish(skills_root, bundle, &mut || Ok(()))
}

fn publish(
    skills_root: &Path,
    bundle: &WorkspaceSkillBundle,
    step: &mut Step<'_>,
) -> Result<ProjectionReport, Error> {
    verify_workspace_skill_bundle(bundle)?;
    let root = private_root(skills_root)?;
    // Serialize first-use safety checks before even creating a lock file.
    fs::flock(&root, FlockOperation::LockExclusive)?;
    let present = kind(&root, MANAGED)?.is_some();
    if present {
        existing_digest(&root)?;
    }
    let leftovers = interrupted(&root)?;
    let _lock = lock_file(&root, step)?;
    let current = if present {
        existing_digest(&root)?
    } else {
        None
    };
    if !leftovers.is_empty() {
        for name in leftovers {
            remove_tree(&root, &name, 0, step)?;
        }
        root.sync_all()?;
    }
    let expected = &bundle.expected_digest;
    if current.as_ref() != Some(expected) {
        let entropy = crate::sealed_envelope::random_bytes::<10>().map_err(|_| Error::Staging)?;
        let nonce =
            uuid::Builder::from_unix_timestamp_millis(bundle.revision, &entropy).into_uuid();
        let staging = format!("{STAGING}{nonce}");
        let old = format!("{OLD}{nonce}");
        let dir = tree::create_dir(&root, &staging, step)?;
        tree::stage(&dir, &bundle.skills, step)?;
        if read_digest(&dir)?.as_ref() != Some(expected) {
            return Err(Error::DigestMismatch);
        }
        if present {
            fs::renameat(&root, MANAGED, &root, &old)?;
            step()?;
        }
        fs::renameat(&root, &staging, &root, MANAGED)?;
        step()?;
        root.sync_all()?;
        if present {
            remove_tree(&root, &old, 0, step)?;
            root.sync_all()?;
        }
    }
    inspect(&root, bundle.revision, expected)
}

#[cfg(test)]
#[path = "skill_projection_test.rs"]
mod tests;
