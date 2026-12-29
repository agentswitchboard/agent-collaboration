//! Translate native errors for both fresh and resumed threads.
use super::SessionSetupError;
use codex_native_integration::{NativeConnectionError, NativeProtocolConnection};

/// What went wrong with a request that opens a thread. Codex refuses one whose required tool
/// servers do not come, and then nothing of it is left.
pub(super) fn map_thread_failure(
    error: NativeConnectionError,
    connection: &mut NativeProtocolConnection,
) -> SessionSetupError {
    let rejection = connection.take_last_rejection();
    match rejection
        .as_ref()
        .and_then(codex_native_integration::required_tool_server_failure)
    {
        Some(reason) => {
            tracing::warn!(
                reason,
                "Codex did not open a thread: it cannot have its tools"
            );
            SessionSetupError::ToolServersUnavailable { reason }
        }
        None => map_native_failure(error),
    }
}

pub(super) fn map_native_failure(error: NativeConnectionError) -> SessionSetupError {
    match error {
        NativeConnectionError::Unavailable => SessionSetupError::Unavailable,
        NativeConnectionError::UnavailableWithCause(_) => SessionSetupError::Unavailable,
        NativeConnectionError::InvalidInput => SessionSetupError::InvalidParameters,
        NativeConnectionError::Rejected { .. } => SessionSetupError::NativeRejected,
        _ => SessionSetupError::OutcomeUnknown,
    }
}
