use crate::WorkspaceSkillBundle;
use workspace_ids::WorkspaceId;

/// The pinned local revision and its complete set of expected skills.
#[derive(Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspacePluginManifest {
    pub workspace_id: WorkspaceId,
    pub bundle_revision: u64,
    pub digest: String,
    pub expected_skill_names: Vec<String>,
}

impl WorkspacePluginManifest {
    pub fn for_bundle(workspace_id: &WorkspaceId, bundle: &WorkspaceSkillBundle) -> Self {
        let mut names = bundle
            .skills
            .iter()
            .map(|skill| skill.name.clone())
            .collect::<Vec<_>>();
        names.sort_unstable();
        Self {
            workspace_id: workspace_id.clone(),
            bundle_revision: bundle.revision,
            digest: bundle.expected_digest.clone(),
            expected_skill_names: names,
        }
    }

    pub fn from_json(bytes: &[u8]) -> serde_json::Result<Self> {
        serde_json::from_slice(bytes)
    }

    pub fn to_json(&self) -> serde_json::Result<Vec<u8>> {
        serde_json::to_vec(self)
    }
}
