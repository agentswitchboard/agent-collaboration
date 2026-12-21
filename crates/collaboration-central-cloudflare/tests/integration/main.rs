//! Native business oracle over the compiled Worker's real org and workspace objects.
#[cfg(all(test, not(target_arch = "wasm32")))]
mod workspace_requests;
