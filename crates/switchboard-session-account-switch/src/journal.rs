//! Mutation records relative to the managed profile homes.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MoveJournal {
    pub created_in_target: Vec<String>,
    pub prior_target_brain_symlink: Option<String>,
    pub repointed_symlinks: Vec<(String, String)>,
    pub replaced_target_annotations: Vec<String>,
    pub quarantined_source: Vec<String>,
}
