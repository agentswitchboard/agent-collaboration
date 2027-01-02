//! One discovery result replaces both the visible skills and their private wire paths.
use super::connection::Connection;
use serde_json::{Value, json};
use session_event_model::{
    ProviderSkill, ProviderSkillScope, SkillInvocationName, SkillRowError, SkillRowErrorReason,
    SkillSourceError, SkillView,
};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};
use vendor_protocol::codex::{SkillMetadata, SkillScope, SkillsListParams, SkillsListResponse};

pub(crate) type SkillPaths = HashMap<String, PathBuf>;
const SKILL_LIMIT: usize = 1024;

pub(crate) async fn discover(
    connection: &mut Connection,
    cwd: &Path,
    reload: bool,
) -> (SkillPaths, SkillView) {
    let params = json!({"cwds":[cwd.to_string_lossy()],"forceReload":reload});
    match connection.request::<SkillsListParams>(params).await {
        Ok(response) => inventory(response, cwd),
        Err(_) => (
            SkillPaths::new(),
            SkillView::Unavailable(SkillSourceError::ProviderUnavailable),
        ),
    }
}

fn inventory(response: Value, cwd: &Path) -> (SkillPaths, SkillView) {
    let Ok(response) = serde_json::from_value::<SkillsListResponse>(response) else {
        return (
            SkillPaths::new(),
            SkillView::Unavailable(SkillSourceError::MalformedMetadata),
        );
    };
    let mut paths = SkillPaths::new();
    let mut skills = Vec::new();
    let mut errors = Vec::new();
    let mut ambiguous = HashSet::new();
    for entry in response.data {
        if Path::new(&entry.cwd) != cwd {
            continue;
        }
        for error in entry.errors {
            // Keep local directories and diagnostic text out of the client inventory.
            let path = Path::new(&error.path);
            let name = if path.ends_with("SKILL.md") {
                path.parent().and_then(Path::file_name)
            } else {
                path.file_name()
            };
            errors.push(SkillRowError {
                advertised_name: name.unwrap_or_default().to_string_lossy().into_owned(),
                reason: SkillRowErrorReason::MalformedMetadata,
            });
        }
        for skill in entry.skills.into_iter().filter(|s| s.enabled) {
            if ambiguous.contains(&skill.name) {
                continue;
            }
            if paths.remove(&skill.name).is_some() {
                ambiguous.insert(skill.name.clone());
                errors.push(SkillRowError {
                    advertised_name: skill.name,
                    reason: SkillRowErrorReason::AmbiguousName,
                });
                continue;
            }
            if skills.len() >= SKILL_LIMIT {
                continue;
            }
            match project(&skill) {
                Ok(row) => {
                    skills.push(row);
                    paths.insert(skill.name, PathBuf::from(skill.path));
                }
                Err(reason) => errors.push(SkillRowError {
                    advertised_name: skill.name,
                    reason,
                }),
            }
        }
    }
    skills.retain(|row| paths.contains_key(row.invocation_name.as_str()));
    (paths, SkillView::Available { skills, errors })
}

fn project(skill: &SkillMetadata) -> Result<ProviderSkill, SkillRowErrorReason> {
    if skill.name.contains(char::is_whitespace) || skill.name.starts_with(['$', '/']) {
        return Err(SkillRowErrorReason::UninvocableName);
    }
    if skill.path.is_empty() || skill.path.contains('\0') {
        return Err(SkillRowErrorReason::MalformedMetadata);
    }
    let invocation_name = SkillInvocationName::new(skill.name.clone())
        .map_err(|_| SkillRowErrorReason::UninvocableName)?;
    let description = skill
        .interface
        .as_ref()
        .and_then(Option::as_ref)
        .and_then(|interface| {
            interface
                .short_description
                .as_ref()
                .and_then(Option::as_ref)
        })
        .or_else(|| skill.short_description.as_ref().and_then(Option::as_ref))
        .unwrap_or(&skill.description)
        .clone();
    let scope = match skill.scope {
        SkillScope::User => ProviderSkillScope::User,
        SkillScope::Repo => ProviderSkillScope::Repo,
        SkillScope::Admin | SkillScope::System => ProviderSkillScope::System,
    };
    Ok(ProviderSkill {
        invocation_name,
        description,
        scope,
    })
}

#[cfg(test)]
#[path = "skills_test.rs"]
mod tests;
