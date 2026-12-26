//! Workspace extensions on this Mac: the synced skills, and plugins that are fetched,
//! prepared for review and published after a confirmation. Nothing here runs plugin code.
//!
//! Two stores exist for now. `skill_projection` replaces its whole workspace folder at
//! every sync, so published plugins have their own root, `RESULTS_FOLDER` in
//! `plugin_folders`. The skills copy joins it in the next pass; that constant is the only
//! place that names the root.
#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
#![cfg(unix)]

mod commit_listing;
mod commit_source;
mod folder_contents;
mod git_process;
mod github_commits;
mod plugin_error;
mod plugin_folders;
mod plugin_preparation;
mod plugin_publication;
mod plugin_reference;
mod plugin_verification;
mod prepared_plugins;
mod published_record;
mod replaced_results;
pub mod skill_projection;
mod startup_declarations;
#[cfg(test)]
mod test_repository;

pub use commit_source::{
    CommitDownload, CommitEntry, CommitSource, FolderListing, SourceFuture, WriteAllowance,
};
pub use folder_contents::FilesDigest;
pub use github_commits::GitHubCommits;
pub use plugin_error::{ConfirmationMismatch, PluginError, PluginFailureCode};
pub use plugin_preparation::{
    MAX_DOWNLOAD_BYTES, MAX_WRITTEN_BYTES, MAX_WRITTEN_FILES, PreparationOutcome,
    prepare_workspace_plugins,
};
pub use plugin_publication::{
    MAX_PUBLISHED_BYTES, PluginConfirmation, PublishedPlugins, publish_confirmed_plugins,
};
pub use plugin_reference::{
    CommitId, GitHubCommit, GitHubOwner, GitHubRepository, PluginFolder, PluginName, PluginProgram,
    PluginReference, PluginSource,
};
pub use plugin_verification::{VerifiedFolder, VerifiedPlugins, verified_plugins};
pub use prepared_plugins::{PreparationRequest, PreparedPlugin, PreparedPlugins, PreparedState};
pub use published_record::MacRun;
pub use replaced_results::{ReplacedResultsCleanup, remove_replaced_results};
pub use startup_declarations::{
    DeclaredStartup, StartedAction, StartupKind, StartupRules, claude_lists_skill,
};
