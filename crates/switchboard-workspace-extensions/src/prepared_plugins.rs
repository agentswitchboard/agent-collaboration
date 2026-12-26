//! What the Mac prepared for one workspace: the list a person reviews and confirms.
use crate::{
    DeclaredStartup, FilesDigest, PluginError, PluginFailureCode, PluginProgram, PluginReference,
    PluginSource, StartupRules, folder_contents::FieldDigest,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use workspace_ids::WorkspaceId;

#[derive(Clone, Debug)]
pub struct PreparationRequest {
    pub workspace_id: WorkspaceId,
    pub plugins: Vec<PluginReference>,
    /// The programs of this Mac that the person is shown.
    pub programs: BTreeSet<PluginProgram>,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(tag = "state", deny_unknown_fields, rename_all = "camelCase")]
pub enum PreparedState {
    /// Can be chosen.
    Ready {
        programs: BTreeSet<PluginProgram>,
        startups: Vec<DeclaredStartup>,
        digest: FilesDigest,
        bytes: u64,
    },
    /// Shown with the reason. It has no files here.
    Refused {
        code: PluginFailureCode,
        reason: String,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PreparedPlugin {
    pub reference: PluginReference,
    pub state: PreparedState,
}

/// Plugins are in the order of their names, whatever order the workspace lists them in.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PreparedPlugins {
    workspace_id: WorkspaceId,
    digest: FilesDigest,
    /// The programs that the review was made for, with the rules that made each list.
    rules: BTreeMap<PluginProgram, StartupRules>,
    plugins: Vec<PreparedPlugin>,
}

impl PreparedPlugins {
    pub(crate) fn new(
        workspace_id: WorkspaceId,
        rules: BTreeMap<PluginProgram, StartupRules>,
        plugins: Vec<PreparedPlugin>,
    ) -> Self {
        Self {
            digest: digest_of(&workspace_id, &rules, &plugins),
            workspace_id,
            rules,
            plugins,
        }
    }

    /// A stored list counts only if its digest still describes it.
    pub(crate) fn checked(self, workspace_id: &WorkspaceId) -> Result<Self, PluginError> {
        if self.workspace_id == *workspace_id
            && self.digest == digest_of(workspace_id, &self.rules, &self.plugins)
        {
            Ok(self)
        } else {
            Err(PluginError::DamagedRecord)
        }
    }

    /// Over all prepared files and the rules of the lists. A confirmation names it, so an
    /// old yes does not cover a list that newer rules made longer.
    #[must_use]
    pub const fn digest(&self) -> &FilesDigest {
        &self.digest
    }

    /// The programs that the review was made for.
    #[must_use]
    pub fn programs(&self) -> BTreeSet<PluginProgram> {
        self.rules.keys().copied().collect()
    }

    #[must_use]
    pub fn rules(&self, program: PluginProgram) -> Option<&StartupRules> {
        self.rules.get(&program)
    }

    #[must_use]
    pub fn plugins(&self) -> &[PreparedPlugin] {
        &self.plugins
    }
}

fn digest_of(
    workspace_id: &WorkspaceId,
    rules: &BTreeMap<PluginProgram, StartupRules>,
    plugins: &[PreparedPlugin],
) -> FilesDigest {
    let mut prepared = FieldDigest::new("switchboard.workspace-plugins.prepared.v2");
    prepared.field(workspace_id.as_str().as_bytes());
    prepared.length(rules.len() as u64);
    for (program, StartupRules { loader, edition }) in rules {
        prepared.field(program.folder_name().as_bytes());
        prepared.field(loader.as_bytes());
        prepared.length(u64::from(*edition));
    }
    for PreparedPlugin { reference, state } in plugins {
        let PreparedState::Ready { digest, .. } = state else {
            continue;
        };
        let PluginSource::GitHub { commit, folder } = &reference.source;
        for field in [
            reference.name.as_str(),
            "github",
            commit.owner.as_str(),
            commit.repository.as_str(),
            commit.commit.as_str(),
            folder.as_str(),
            digest.as_str(),
        ] {
            prepared.field(field.as_bytes());
        }
    }
    prepared.finish()
}
