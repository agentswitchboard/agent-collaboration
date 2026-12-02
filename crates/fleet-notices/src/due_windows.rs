//! Discover due notice windows from the Engine's due index.
#[cfg(test)]
const NOTICE_WINDOW_LIST: &str = include_str!("queries/read_due_notice_windows.sql");

pub async fn due_notice_windows(
    host: &impl fleet_runtime_ports::CentralStore,
    cutoff: central_engine_model::EngineTime,
    limit: usize,
) -> Result<Vec<central_engine_model::DueRow>, fleet_engine::DueDiscoveryError> {
    fleet_engine::read_due_rows(
        host,
        central_engine_model::DueListKind::NoticeWindows,
        cutoff,
        limit,
    )
    .await
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "due_windows_test.rs"]
mod tests;
