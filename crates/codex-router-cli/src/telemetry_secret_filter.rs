//! The log levels no configuration can raise, for targets whose diagnostics carry wire frames.
//!
//! Two crates format whole frames into their logs. ACP's JSON-RPC transport logs raw frames at
//! trace, and its incoming actor formats malformed-frame error data at warn. tungstenite (and
//! tokio-tungstenite over it) traces every outgoing WebSocket frame with its payload: on the
//! Central link that payload is a parent session's approval call, which carries the session's
//! secret (`approvals/DEL-15`, V13). Their warnings stay useful; nothing below them may reach a
//! log, whatever `RUST_LOG` says.
//!
//! The caps apply twice: as directives appended after the configured filter (the last
//! directive for a target wins), and as a programmatic layer filter that no directive can
//! override.

/// The caps as `EnvFilter` directives, appended after whatever filter is configured.
pub(super) const SECRET_SUPPRESSION_DIRECTIVES: &str = ",agent_client_protocol=warn,agent_client_protocol::jsonrpc::incoming_actor=error,tungstenite=warn,tokio_tungstenite=warn";

/// Targets whose events above `WARN` carry wire frames.
const WARN_CAPPED_TARGETS: [&str; 3] =
    ["agent_client_protocol", "tungstenite", "tokio_tungstenite"];

/// Targets whose events above `ERROR` carry wire frames.
const ERROR_CAPPED_TARGETS: [&str; 1] = ["agent_client_protocol::jsonrpc::incoming_actor"];

/// Whether `target` is `crate_or_module` or one of its submodules.
fn within(target: &str, crate_or_module: &str) -> bool {
    target
        .strip_prefix(crate_or_module)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with("::"))
}

/// The non-overridable layer filter: the caps hold even when `RUST_LOG` sets a target-specific
/// directive such as `tungstenite=trace`.
pub(super) fn secret_suppression_filter<S>() -> impl tracing_subscriber::layer::Filter<S> + Clone {
    tracing_subscriber::filter::filter_fn(|metadata| {
        let target = metadata.target();
        if ERROR_CAPPED_TARGETS
            .iter()
            .any(|capped| within(target, capped))
        {
            return *metadata.level() <= tracing::Level::ERROR;
        }
        if WARN_CAPPED_TARGETS
            .iter()
            .any(|capped| within(target, capped))
        {
            return *metadata.level() <= tracing::Level::WARN;
        }
        true
    })
}

#[cfg(test)]
#[path = "telemetry_secret_filter_test.rs"]
mod tests;
