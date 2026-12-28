//! Every command that a chat runs in Rex tells the Router the chat's pane when it is done.
use collaboration_client::{
    RexPaneOfChat, interactive_session_token::router_root_for_service_directory,
};
use std::{ffi::OsString, path::PathBuf};

/// The Router that a command with these arguments speaks to, if its folder can be told.
#[must_use]
pub fn named_router_root(arguments: &[OsString]) -> Option<PathBuf> {
    const FLAG: &str = "--service-directory";
    let mut words = arguments.iter().filter_map(|word| word.to_str());
    let explicit = words.find_map(|word| Some(word.strip_prefix(FLAG)?.strip_prefix('=')));
    let explicit = match explicit {
        Some(Some(directory)) => Some(directory.to_owned()),
        Some(None) => Some(words.next()?.to_owned()),
        None => None,
    };
    let directory = crate::endpoint_commands::resolve_directory(explicit.map(PathBuf::from));
    router_root_for_service_directory(&directory.ok()?).map(ToOwned::to_owned)
}

/// Costs nothing outside Rex. Says nothing to the caller, whatever comes of it.
pub fn announce_rex_pane(router_root: Option<PathBuf>) {
    let Some((root, pane)) = router_root.zip(RexPaneOfChat::from_environment(|name| {
        std::env::var_os(name)
    })) else {
        return;
    };
    if let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        runtime.block_on(pane.announce(&root, &router_clock::SystemRuntimeClock::new()));
    }
}

#[cfg(test)]
#[path = "rex_pane_commands_test.rs"]
mod tests;
