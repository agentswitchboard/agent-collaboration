use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Component, Path, PathBuf},
};
use workspace_ids::WorkspaceId;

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExtensionDiscoveryStatus {
    Unchecked,
    Matched,
    Partial,
    Failed,
}

/// Only Claude's session identifies the workspace behind its unqualified plugin prefix.
pub enum ExtensionDiscoveryProbe<'a> {
    Unchecked,
    Failed {
        observed_at_ms: i64,
        error_code: &'a str,
    },
    Claude {
        observed_at_ms: i64,
        session_workspace_id: &'a WorkspaceId,
        commands: &'a [String],
    },
    Codex {
        observed_at_ms: i64,
        codex_home: &'a Path,
        paths: &'a [PathBuf],
    },
    Antigravity {
        observed_at_ms: i64,
        commands: &'a [String],
    },
}

/// Names are scoped to one workspace and stripped of the harness namespace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileExtensionDiscovery {
    pub workspace_id: WorkspaceId,
    pub bundle_revision: u64,
    pub written_state: ProjectionState,
    pub expected_skill_names: BTreeSet<String>,
    pub discovered_skill_names: BTreeSet<String>,
    pub observed_at_ms: Option<i64>,
    pub error_code: Option<String>,
}

/// Compare the local manifest with one live observation. A successful write
/// alone cannot establish that a harness discovered any of the skills.
pub fn evaluate_extension_discovery(
    workspace_id: WorkspaceId,
    report: &ProjectionReport,
    expected_skill_names: BTreeSet<String>,
    probe: ExtensionDiscoveryProbe<'_>,
) -> ProfileExtensionDiscovery {
    use ExtensionDiscoveryProbe as Probe;
    let mut discovery = ProfileExtensionDiscovery {
        workspace_id,
        bundle_revision: report.revision,
        written_state: report.state,
        expected_skill_names,
        discovered_skill_names: BTreeSet::new(),
        observed_at_ms: None,
        error_code: None,
    };
    let observed_at_ms = match probe {
        Probe::Unchecked => return discovery,
        Probe::Failed {
            observed_at_ms,
            error_code,
        } => {
            discovery.error_code = Some(error_code.to_owned());
            observed_at_ms
        }
        Probe::Claude {
            observed_at_ms,
            session_workspace_id,
            commands,
        } => {
            if session_workspace_id != &discovery.workspace_id {
                return discovery;
            }
            discovery.discovered_skill_names = command_skills(commands, "switchboard:");
            observed_at_ms
        }
        Probe::Codex {
            observed_at_ms,
            codex_home,
            paths,
        } => {
            let root = codex_home
                .join("skills/switchboard.managed")
                .join(discovery.workspace_id.as_str());
            discovery.discovered_skill_names = paths
                .iter()
                .filter_map(|path| codex_skill_name(&root, path))
                .map(str::to_owned)
                .collect();
            observed_at_ms
        }
        Probe::Antigravity {
            observed_at_ms,
            commands,
        } => {
            let prefix = format!("switchboard-{}-", discovery.workspace_id.as_str());
            discovery.discovered_skill_names = command_skills(commands, &prefix);
            observed_at_ms
        }
    };
    discovery.observed_at_ms = Some(observed_at_ms);
    discovery
}

fn command_skills(commands: &[String], prefix: &str) -> BTreeSet<String> {
    commands
        .iter()
        .filter_map(|name| name.strip_prefix(prefix))
        .filter(|name| valid_skill_name(name))
        .map(str::to_owned)
        .collect()
}

fn codex_skill_name<'a>(root: &Path, path: &'a Path) -> Option<&'a str> {
    let mut relative = path.strip_prefix(root).ok()?.components();
    let Component::Normal(directory) = relative.next()? else {
        return None;
    };
    let name = directory.to_str()?;
    if !valid_skill_name(name)
        || !matches!(relative.next(), Some(Component::Normal(_)))
        || !relative.all(|part| matches!(part, Component::Normal(_)))
    {
        return None;
    }
    Some(name)
}

impl ProfileExtensionDiscovery {
    pub fn missing_skill_names(&self) -> impl Iterator<Item = &str> {
        self.expected_skill_names
            .difference(&self.discovered_skill_names)
            .map(String::as_str)
    }

    pub fn discovery_status(&self) -> ExtensionDiscoveryStatus {
        use ExtensionDiscoveryStatus as Status;
        use ProjectionState as Written;
        match self.written_state {
            Written::Failed => Status::Failed,
            Written::Unprojected | Written::Syncing | Written::DriftDetected => Status::Unchecked,
            Written::Projected if self.observed_at_ms.is_none() => Status::Unchecked,
            Written::Projected if self.error_code.is_some() => Status::Failed,
            Written::Projected if self.missing_skill_names().next().is_none() => Status::Matched,
            Written::Projected if self.discovered_skill_names.is_empty() => Status::Failed,
            Written::Projected => Status::Partial,
        }
    }
}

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
    #[error("invalid relative skill path")]
    InvalidPath,
    #[error("duplicate path or conflicting path case")]
    PathCollision,
    #[error("skill file shadows a directory")]
    FileShadowsDirectory,
    #[error("skill content contains a NUL byte")]
    UnsafeContent,
    #[error("skills exceed the bundle budget")]
    TooLarge,
}
use SkillBundleValidationError as Invalid;

/// Bound counts before sorting. Even the shortest wire records require
/// a skill name and SKILL.md entry, or a path and content for each file.
pub const MAX_SKILL_BUNDLE_BYTES: usize = 512 * 1024;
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

fn valid_skill_name(name: &str) -> bool {
    name.len() <= 64
        && safe_component(name)
        && !name.contains("..")
        && !name.bytes().any(|b| b.is_ascii_uppercase())
}

fn validate_files(files: &[WorkspaceSkillFile], remaining: &mut usize) -> Result<(), Invalid> {
    let mut paths = BTreeSet::new();
    let mut directories = BTreeMap::new();
    for file in files {
        let path = &file.path;
        if path.len() > 512 || !path.split('/').all(safe_component) {
            return Err(Invalid::InvalidPath);
        }
        *remaining = remaining
            .checked_sub(8 + path.len())
            .and_then(|n| n.checked_sub(file.content.len()))
            .ok_or(Invalid::TooLarge)?;
        if file.content.contains('\0') {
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
    validate_skill_tree(skills, MAX_SKILL_BUNDLE_BYTES)
}

/// A compiler may expand entry documents with workspace-qualified frontmatter
/// after validating the source bundle against its transport limit.
pub fn validate_compiled_skills(skills: &[WorkspaceSkillSpec]) -> Result<(), Invalid> {
    validate_skill_tree(skills, usize::MAX)
}

fn validate_skill_tree(skills: &[WorkspaceSkillSpec], limit: usize) -> Result<(), Invalid> {
    if skills.len() > MAX_WORKSPACE_SKILLS {
        return Err(Invalid::TooLarge);
    }
    let mut remaining = limit - 4;
    let mut files_left = MAX_WORKSPACE_SKILL_FILES;
    let mut names = BTreeSet::new();
    for skill in skills {
        let name = &skill.name;
        if !valid_skill_name(name) {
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
