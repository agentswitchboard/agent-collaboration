//! Whether a Codex folder has a thread. The Router and the terminal programs both find a
//! session's owner with this.
use crate::StoredThreadCatalog;
use std::path::Path;

/// The folder has a catalogue that could not be read, so it may have the thread.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UnreadThreadFolder;

/// Also true for an archived thread: it still belongs to its folder.
pub async fn folder_holds_thread(
    codex_home: &Path,
    thread: &str,
) -> Result<bool, UnreadThreadFolder> {
    // A folder in which Codex never ran has no catalogue.
    match tokio::fs::try_exists(codex_home.join("state_5.sqlite")).await {
        Ok(false) => return Ok(false),
        Ok(true) => {}
        Err(_) => return Err(UnreadThreadFolder),
    }
    let catalogue = StoredThreadCatalog::open_with_short_wait(codex_home)
        .await
        .map_err(|_| UnreadThreadFolder)?;
    let found = catalogue.contains_thread(thread).await;
    catalogue.close().await;
    found.map_err(|_| UnreadThreadFolder)
}
