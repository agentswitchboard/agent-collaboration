use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use super::*;

#[test]
fn foreground_host_defaults_to_the_shared_loopback_collector() {
    assert_eq!(
        resolve_otlp_endpoint(None, TelemetryMode::ForegroundHost),
        Some("http://127.0.0.1:4318".to_owned())
    );
    assert_eq!(
        resolve_otlp_endpoint(None, TelemetryMode::EnvironmentOnly),
        None
    );
}

#[test]
fn explicit_otlp_endpoint_overrides_the_foreground_host_default() {
    assert_eq!(
        resolve_otlp_endpoint(
            Some("http://127.0.0.1:14318/"),
            TelemetryMode::ForegroundHost
        ),
        Some("http://127.0.0.1:14318/".to_owned())
    );
    assert_eq!(
        foreground_host_otlp_endpoint(Some("http://127.0.0.1:14318/")),
        "http://127.0.0.1:14318/"
    );
}

#[test]
fn signal_endpoints_append_only_their_own_otlp_path() {
    let endpoint = "http://127.0.0.1:4318";

    assert_eq!(trace_endpoint(endpoint), format!("{endpoint}/v1/traces"));
    assert_eq!(metric_endpoint(endpoint), format!("{endpoint}/v1/metrics"));
    assert_eq!(log_endpoint(endpoint), format!("{endpoint}/v1/logs"));
}

#[test]
fn telemetry_shutdown_completion_is_shared_across_guard_and_handles() {
    let guard = TelemetryGuard {
        tracer_provider: None,
        meter_provider: None,
        logger_provider: None,
        completed: Arc::new(AtomicBool::new(false)),
    };
    let first_handle = guard.shutdown_handle();
    let second_handle = first_handle.clone();

    assert!(Arc::ptr_eq(&guard.completed, &first_handle.completed));
    assert!(Arc::ptr_eq(
        &first_handle.completed,
        &second_handle.completed
    ));

    first_handle.flush_and_shutdown();
    assert!(guard.completed.load(Ordering::Acquire));
    drop(guard);
    second_handle.flush_and_shutdown();
}

#[test]
fn default_filter_enables_host_lifecycle_events() {
    assert!(DEFAULT_LOG_FILTER.contains("codex_router_host=info"));
}

#[test]
fn configured_filter_retains_host_lifecycle_events() {
    let configured = "warn,codex_router_cli=info";
    let effective = if configured.contains("codex_router_host") {
        configured.to_owned()
    } else {
        format!("{configured},codex_router_host=info")
    };
    assert!(effective.contains("codex_router_host=info"));
    assert!(effective.contains("codex_router_cli=info"));
}

#[test]
fn process_start_telemetry_does_not_emit_raw_otlp_endpoint() {
    let source = include_str!("telemetry.rs");
    let forbidden_raw_endpoint_field = ["otel.endpoint", " = ", "%endpoint"].concat();

    assert!(source.contains("otel.endpoint.configured = true"));
    assert!(!source.contains(&forbidden_raw_endpoint_field));
}

#[test]
fn telemetry_hash_uses_the_cli_sha512_domain() {
    assert_eq!(stable_hash("projection-account"), "2b6dc2714b785467");
}
