//! The check before a session gets a plugin: are the files still the confirmed ones?
use crate::{
    PluginError, PluginName, PluginProgram, PreparationRequest, PreparedPlugins, PreparedState,
    folder_contents::{read_folder_contents, sorted_names},
    plugin_folders::{plugin_folder, program_folder, result_folder},
    published_record::{PublishedResult, WorkspaceResults},
    startup_declarations::startup_rules,
};
use std::path::{Path, PathBuf};
use workspace_ids::WorkspaceId;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VerifiedFolder {
    pub name: PluginName,
    pub path: PathBuf,
}

/// The plugins of one program, by what a session may do with them.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct VerifiedPlugins {
    /// Right, byte for byte.
    pub folders: Vec<VerifiedFolder>,
    /// Changed or missing. The next Sync fetches them again.
    pub damaged: Vec<PluginName>,
    /// Undamaged as far as we know, but what they start was read with other rules than
    /// today's. The next Sync shows a new list, and it needs a new confirmation.
    pub outdated: Vec<PluginName>,
}

impl VerifiedPlugins {
    fn is_good(&self) -> bool {
        self.damaged.is_empty() && self.outdated.is_empty()
    }
}

/// An empty answer means that nothing is published for the program.
pub fn verified_plugins(
    router_root: &Path,
    workspace_id: &WorkspaceId,
    program: PluginProgram,
) -> Result<VerifiedPlugins, PluginError> {
    let results = WorkspaceResults::of(router_root, workspace_id)?;
    // The record changes in one step and its folder never does, so no lock is needed.
    match results.read()? {
        Some(record) => Ok(verify_result(&results.folder, &record.current, program)),
        None => Ok(VerifiedPlugins::default()),
    }
}

fn verify_result(
    workspace: &Path,
    result: &PublishedResult,
    program: PluginProgram,
) -> VerifiedPlugins {
    let root = result_folder(workspace, result.number);
    let mut verified = VerifiedPlugins::default();
    let Some(rules) = result.prepared.rules(program) else {
        return verified;
    };
    let outdated = *rules != startup_rules(program);
    for plugin in result.prepared.plugins() {
        let name = &plugin.reference.name;
        let PreparedState::Ready {
            programs, digest, ..
        } = &plugin.state
        else {
            continue;
        };
        if !programs.contains(&program) || !result.chosen.contains(name) {
            continue;
        }
        if outdated {
            verified.outdated.push(name.clone());
            continue;
        }
        let path = plugin_folder(&root, program, name, result.number);
        // An unreadable folder is a damaged one, whatever the reason.
        if read_folder_contents(&path).is_ok_and(|contents| contents.digest == *digest) {
            verified.folders.push(VerifiedFolder {
                name: name.clone(),
                path,
            });
        } else {
            verified.damaged.push(name.clone());
        }
    }
    // Antigravity searches one folder that all plugins share. A damaged plugin, or one that
    // somebody added, would be found together with the good ones.
    if program == PluginProgram::Antigravity
        && (!verified.damaged.is_empty() || !holds_only(&root, &verified.folders))
    {
        let good = std::mem::take(&mut verified.folders);
        verified
            .damaged
            .extend(good.into_iter().map(|folder| folder.name));
        verified.damaged.sort_unstable();
    }
    verified
}

fn holds_only(result: &Path, folders: &[VerifiedFolder]) -> bool {
    if folders.is_empty() {
        return true;
    }
    let shared = program_folder(result, PluginProgram::Antigravity);
    let plugins = shared.join(".agents/plugins");
    let is = |folder: &Path, expected: &[&str]| {
        sorted_names(folder).is_ok_and(|names| {
            names
                .iter()
                .map(String::as_str)
                .eq(expected.iter().copied())
        })
    };
    let names: Vec<_> = folders.iter().map(|folder| folder.name.as_str()).collect();
    is(&shared, &[".agents"]) && is(&shared.join(".agents"), &["plugins"]) && is(&plugins, &names)
}

/// The published list, when a new Sync of the same plugins for the same programs could
/// give nothing better: every plugin was usable, was chosen, is undamaged and was read with
/// today's rules.
pub(crate) fn intact_result_for(
    router_root: &Path,
    request: &PreparationRequest,
) -> Result<Option<PreparedPlugins>, PluginError> {
    let results = WorkspaceResults::of(router_root, &request.workspace_id)?;
    let current = match results.read() {
        Ok(Some(record)) => record.current,
        // A damaged record is replaced by the next publication.
        Ok(None) | Err(PluginError::DamagedRecord) => return Ok(None),
        Err(error) => return Err(error),
    };
    let prepared = &current.prepared;
    let complete = prepared.programs() == request.programs
        && prepared
            .plugins()
            .iter()
            .map(|plugin| &plugin.reference)
            .eq(&request.plugins)
        && prepared.plugins().iter().all(|plugin| {
            matches!(plugin.state, PreparedState::Ready { .. })
                && current.chosen.contains(&plugin.reference.name)
        });
    Ok((complete && is_intact(&results.folder, &current)).then_some(current.prepared))
}

pub(crate) fn is_intact(workspace: &Path, result: &PublishedResult) -> bool {
    result_folder(workspace, result.number).is_dir()
        && result
            .prepared
            .programs()
            .into_iter()
            .all(|program| verify_result(workspace, result, program).is_good())
}
