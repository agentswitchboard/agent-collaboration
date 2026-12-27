//! Where the managed Codex accounts of this Mac keep their sessions, for a program of the
//! owner that lists stored sessions itself.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CodexAccountFolder {
    pub codex_home: PathBuf,
    /// What the owner calls the account. Only the owner's own programs show it.
    pub label: String,
}

/// Without the label, which can be an address of a person and belongs in no log.
impl std::fmt::Debug for CodexAccountFolder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CodexAccountFolder")
            .field("codex_home", &self.codex_home)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CodexAccountFolders {
    pub accounts: Vec<CodexAccountFolder>,
    /// The Router could not read its accounts, so this list says nothing about them.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unavailable: bool,
}
