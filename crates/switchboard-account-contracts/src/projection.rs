#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectionState {
    Unprojected,
    Syncing,
    Projected,
    DriftDetected,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectionReport {
    pub state: ProjectionState,
    pub revision: u64,
    pub observed_digest: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ProjectionError {
    #[error("extension projection is unsupported")]
    NotSupported,
    #[error("extension projection is unavailable")]
    Unavailable,
    #[error("projected content failed verification")]
    DigestMismatch,
}

use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct WorkspaceSkillFile {
    pub path: String,
    pub content: String,
}

#[derive(Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct WorkspaceSkillSpec {
    pub name: String,
    pub relative_files: Vec<WorkspaceSkillFile>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct WorkspaceSkillBundle {
    pub revision: u64,
    pub expected_digest: String,
    pub skills: Vec<WorkspaceSkillSpec>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SkillBundleValidationError {
    #[error("invalid skill name")]
    InvalidName,
    #[error("duplicate skill name")]
    DuplicateName,
    #[error("skill lacks SKILL.md")]
    MissingEntry,
    #[error("invalid relative documentation path")]
    InvalidPath,
    #[error("duplicate path or conflicting path case")]
    PathCollision,
    #[error("skill file shadows a directory")]
    FileShadowsDirectory,
    #[error("non-declarative or credential-bearing text")]
    UnsafeContent,
    #[error("skills exceed the bundle budget")]
    TooLarge,
}
use SkillBundleValidationError as Invalid;

/// Bound counts before sorting. Even the shortest wire records require
/// a skill name and SKILL.md entry, or a path and content for each file.
pub const MAX_SKILL_BUNDLE_BYTES: usize = 192 * 1024;
pub const MAX_WORKSPACE_SKILLS: usize = MAX_SKILL_BUNDLE_BYTES / 64;
pub const MAX_WORKSPACE_SKILL_FILES: usize = MAX_SKILL_BUNDLE_BYTES / 24;

fn safe_component(part: &str) -> bool {
    !part.is_empty()
        && !part.starts_with('.')
        && !part.ends_with('.')
        && part
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

// Skill documentation may link to public pages. Reject embedded userinfo
// and credential parameters, including markdown links and fragments.
fn contains_credential_url(content: &str) -> bool {
    content.split("://").skip(1).any(|tail| {
        let address = tail.split_whitespace().next().unwrap_or_default();
        let host = address.split(['/', '?', '#']).next().unwrap_or_default();
        host.contains('@')
            || address.split(['?', '&', '#', ';']).skip(1).any(|field| {
                field.split_once('=').is_some_and(|(key, _)| {
                    let key = key.to_ascii_lowercase();
                    key.contains('%')
                        || [
                            "token",
                            "password",
                            "secret",
                            "key",
                            "signature",
                            "auth",
                            "sig",
                            "code",
                        ]
                        .iter()
                        .any(|suffix| key.ends_with(suffix))
                })
            })
    })
}

fn validate_files(files: &[WorkspaceSkillFile], remaining: &mut usize) -> Result<(), Invalid> {
    let mut paths = BTreeSet::new();
    let mut directories = BTreeMap::new();
    for file in files {
        let path = &file.path;
        if path.len() > 512
            || !path.split('/').all(safe_component)
            || !(path.ends_with(".md") || path.ends_with(".txt"))
        {
            return Err(Invalid::InvalidPath);
        }
        *remaining = remaining
            .checked_sub(8 + path.len())
            .and_then(|n| n.checked_sub(file.content.len()))
            .ok_or(Invalid::TooLarge)?;
        if file.content.contains('\0')
            || file.content.trim_start().starts_with("#!")
            || contains_credential_url(&file.content)
        {
            return Err(Invalid::UnsafeContent);
        }
        if !paths.insert(path.to_ascii_lowercase()) {
            return Err(Invalid::PathCollision);
        }
        for (i, _) in path.match_indices('/') {
            let directory = path.get(..i).ok_or(Invalid::InvalidPath)?;
            if directories
                .insert(directory.to_ascii_lowercase(), directory)
                .is_some_and(|prior| prior != directory)
            {
                return Err(Invalid::PathCollision);
            }
        }
    }
    if directories.keys().any(|dir| paths.contains(dir)) {
        return Err(Invalid::FileShadowsDirectory);
    }
    if !files.iter().any(|file| file.path == "SKILL.md") {
        return Err(Invalid::MissingEntry);
    }
    Ok(())
}

/// An empty list replaces the managed namespace with an empty directory.
pub fn validate_workspace_skill_bundle(skills: &[WorkspaceSkillSpec]) -> Result<(), Invalid> {
    if skills.len() > MAX_WORKSPACE_SKILLS {
        return Err(Invalid::TooLarge);
    }
    let mut remaining = MAX_SKILL_BUNDLE_BYTES - 4;
    let mut files_left = MAX_WORKSPACE_SKILL_FILES;
    let mut names = BTreeSet::new();
    for skill in skills {
        let name = &skill.name;
        if name.len() > 64
            || !safe_component(name)
            || name.contains("..")
            || name.bytes().any(|b| b.is_ascii_uppercase())
        {
            return Err(Invalid::InvalidName);
        }
        if !names.insert(name) {
            return Err(Invalid::DuplicateName);
        }
        remaining = remaining
            .checked_sub(8 + name.len())
            .ok_or(Invalid::TooLarge)?;
        files_left = files_left
            .checked_sub(skill.relative_files.len())
            .ok_or(Invalid::TooLarge)?;
        validate_files(&skill.relative_files, &mut remaining)?;
    }
    Ok(())
}

fn encode_count(bytes: &mut Vec<u8>, count: usize) -> Result<(), Invalid> {
    bytes.extend(
        u32::try_from(count)
            .map_err(|_| Invalid::TooLarge)?
            .to_be_bytes(),
    );
    Ok(())
}
fn encode_text(bytes: &mut Vec<u8>, text: &str) -> Result<(), Invalid> {
    encode_count(bytes, text.len())?;
    bytes.extend_from_slice(text.as_bytes());
    Ok(())
}

/// Central hashes sorted UTF-8 fields with big-endian u32 counts and byte lengths.
/// Revision and author are metadata.
pub fn canonical_skill_bundle_bytes(skills: &[WorkspaceSkillSpec]) -> Result<Vec<u8>, Invalid> {
    validate_workspace_skill_bundle(skills)?;
    let mut bytes = Vec::new();
    let mut ordered: Vec<_> = skills.iter().collect();
    ordered.sort_unstable_by_key(|s| &s.name);
    encode_count(&mut bytes, ordered.len())?;
    for skill in ordered {
        encode_text(&mut bytes, &skill.name)?;
        let mut files: Vec<_> = skill.relative_files.iter().collect();
        files.sort_unstable_by_key(|f| &f.path);
        encode_count(&mut bytes, files.len())?;
        for file in files {
            encode_text(&mut bytes, &file.path)?;
            encode_text(&mut bytes, &file.content)?;
        }
    }
    Ok(bytes)
}

#[cfg(test)]
#[path = "projection_test.rs"]
mod tests;
