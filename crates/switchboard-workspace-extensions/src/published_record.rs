//! `manifest.json` of one workspace: which result counts, and which were replaced.
use crate::{
    PluginError, PluginName, PreparedPlugins,
    plugin_folders::{read_record, results_root, write_record},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};
use workspace_ids::WorkspaceId;

/// Names one run of the Mac, from its start to its end. The Host reads it from the system.
/// A folder replaced in an earlier run is used by nothing that is still alive.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(try_from = "String", into = "String")]
pub struct MacRun(String);

impl MacRun {
    pub fn new(value: impl Into<String>) -> Result<Self, PluginError> {
        let value = value.into();
        if value.is_empty() || value.len() > 128 || value.chars().any(char::is_control) {
            return Err(PluginError::invalid("not the name of a run of this Mac"));
        }
        Ok(Self(value))
    }
}

impl TryFrom<String> for MacRun {
    type Error = PluginError;
    fn try_from(value: String) -> Result<Self, PluginError> {
        Self::new(value)
    }
}

impl From<MacRun> for String {
    fn from(value: MacRun) -> Self {
        value.0
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct PublishedResult {
    pub(crate) number: u64,
    /// The whole reviewed list, with the plugins that were refused or not chosen.
    pub(crate) prepared: PreparedPlugins,
    pub(crate) chosen: BTreeSet<PluginName>,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct PublishedRecord {
    pub(crate) current: PublishedResult,
    /// The run of the Mac in which each older result was replaced.
    pub(crate) replaced: BTreeMap<u64, MacRun>,
}

/// One workspace's folder below the results root.
pub(crate) struct WorkspaceResults {
    pub(crate) folder: PathBuf,
    workspace_id: WorkspaceId,
}

impl WorkspaceResults {
    pub(crate) fn of(router_root: &Path, workspace_id: &WorkspaceId) -> Result<Self, PluginError> {
        Ok(Self {
            folder: results_root(router_root)?.join(workspace_id.as_str()),
            workspace_id: workspace_id.clone(),
        })
    }

    fn manifest(&self) -> PathBuf {
        self.folder.join("manifest.json")
    }

    pub(crate) fn read(&self) -> Result<Option<PublishedRecord>, PluginError> {
        let Some(record) = read_record::<PublishedRecord>(&self.manifest())? else {
            return Ok(None);
        };
        let prepared = record.current.prepared.checked(&self.workspace_id)?;
        Ok(Some(PublishedRecord {
            current: PublishedResult {
                prepared,
                ..record.current
            },
            replaced: record.replaced,
        }))
    }

    /// Replaces the file in one step: a reader sees the old record or the new one.
    pub(crate) fn write(&self, record: &PublishedRecord) -> Result<(), PluginError> {
        write_record(&self.manifest(), record)
    }
}
