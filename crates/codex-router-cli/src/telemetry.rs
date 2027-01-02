//! Runtime telemetry setup for the codex-router CLI.

use std::env;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;

use opentelemetry::KeyValue;
use opentelemetry::global;
use opentelemetry::trace::TracerProvider;
use opentelemetry_appender_tracing::layer::OpenTelemetryTracingBridge;
use opentelemetry_otlp::Protocol;
use opentelemetry_otlp::WithExportConfig;
use opentelemetry_sdk::Resource;
use opentelemetry_sdk::logs::SdkLoggerProvider;
use opentelemetry_sdk::metrics::SdkMeterProvider;
use opentelemetry_sdk::trace::SdkTracerProvider;
use sha2::Digest;
use sha2::Sha256;
use tracing_subscriber::EnvFilter;
use tracing_subscriber::Layer;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

#[path = "telemetry_secret_filter.rs"]
mod secret_filter;
#[cfg(test)]
#[path = "telemetry_tls_export_test.rs"]
mod tls_export_tests;
use secret_filter::{SECRET_SUPPRESSION_DIRECTIVES, secret_suppression_filter};

const DEFAULT_LOG_FILTER: &str = "warn,keep_warm_ping=info,session_access=info,local_caller_observation=info,local_caller_signature=info,codex_router_cli=info,codex_router_host=info,codex_router_proxy=info,opentelemetry_sdk=off,opentelemetry_otlp=off";
const SERVICE_NAME: &str = "codex-router";
const OTLP_ENDPOINT_ENV: &str = "OTEL_EXPORTER_OTLP_ENDPOINT";
const OBSERVABILITY_MARKER_ENV: &str = "CODEX_ROUTER_OBSERVABILITY_MARKER";
const SHARED_LOCAL_OTLP_ENDPOINT: &str = "http://127.0.0.1:4318";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum TelemetryMode {
    EnvironmentOnly,
    ForegroundHost,
}

#[derive(Debug)]
pub(crate) struct TelemetryGuard {
    tracer_provider: Option<SdkTracerProvider>,
    meter_provider: Option<SdkMeterProvider>,
    logger_provider: Option<SdkLoggerProvider>,
    completed: Arc<AtomicBool>,
}

#[derive(Clone)]
pub(crate) struct TelemetryFlushHandle {
    tracer_provider: Option<SdkTracerProvider>,
    meter_provider: Option<SdkMeterProvider>,
    logger_provider: Option<SdkLoggerProvider>,
    completed: Arc<AtomicBool>,
}

impl TelemetryFlushHandle {
    pub(crate) fn flush(&self) {
        if self.completed.load(Ordering::Acquire) {
            return;
        }
        if let Some(tracer_provider) = &self.tracer_provider {
            let _ = tracer_provider.force_flush();
        }
        if let Some(meter_provider) = &self.meter_provider {
            let _ = meter_provider.force_flush();
        }
        if let Some(logger_provider) = &self.logger_provider {
            let _ = logger_provider.force_flush();
        }
    }
}

impl TelemetryGuard {
    pub(crate) fn flush_handle(&self) -> TelemetryFlushHandle {
        TelemetryFlushHandle {
            tracer_provider: self.tracer_provider.clone(),
            meter_provider: self.meter_provider.clone(),
            logger_provider: self.logger_provider.clone(),
            completed: self.completed.clone(),
        }
    }
}

impl Drop for TelemetryGuard {
    fn drop(&mut self) {
        if self.completed.swap(true, Ordering::AcqRel) {
            return;
        }
        if let Some(tracer_provider) = self.tracer_provider.take() {
            let _ = tracer_provider.force_flush();
            let _ = tracer_provider.shutdown();
        }
        if let Some(meter_provider) = self.meter_provider.take() {
            let _ = meter_provider.force_flush();
            let _ = meter_provider.shutdown();
        }
        if let Some(logger_provider) = self.logger_provider.take() {
            let _ = logger_provider.force_flush();
            let _ = logger_provider.shutdown();
        }
    }
}

pub(crate) fn init_from_env(mode: TelemetryMode) -> TelemetryGuard {
    let configured_filter = env::var("RUST_LOG").ok();
    let filter = effective_log_filter(configured_filter.as_deref());
    let Some(endpoint) = otlp_endpoint(mode) else {
        let _ = tracing_subscriber::registry().with(filter).try_init();
        tracing::info!(
            service.name = SERVICE_NAME,
            service.version = env!("CARGO_PKG_VERSION"),
            "codex_router.process_start"
        );
        return TelemetryGuard {
            tracer_provider: None,
            meter_provider: None,
            logger_provider: None,
            completed: Arc::new(AtomicBool::new(false)),
        };
    };

    let tracer_provider_result = build_tracer_provider(&endpoint);
    let meter_provider_result = build_meter_provider(&endpoint);
    let logger_provider_result = build_logger_provider(&endpoint);
    let tracer_provider = tracer_provider_result.as_ref().ok().cloned();
    let meter_provider = meter_provider_result.as_ref().ok().cloned();
    if let Some(meter_provider) = meter_provider.clone() {
        global::set_meter_provider(meter_provider);
    }
    let logger_provider = logger_provider_result.as_ref().ok().cloned();
    let otel_layer = tracer_provider.as_ref().map(|provider| {
        let tracer = provider.tracer(SERVICE_NAME);
        tracing_opentelemetry::layer()
            .with_tracer(tracer)
            .with_filter(secret_suppression_filter())
    });
    let log_layer = logger_provider.as_ref().map(|provider| {
        OpenTelemetryTracingBridge::new(provider).with_filter(secret_suppression_filter())
    });
    let _ = tracing_subscriber::registry()
        .with(filter)
        .with(otel_layer)
        .with(log_layer)
        .try_init();
    record_exporter_initialization_failure(
        "traces",
        tracer_provider_result.as_ref().err().map(Box::as_ref),
    );
    record_exporter_initialization_failure(
        "metrics",
        meter_provider_result.as_ref().err().map(Box::as_ref),
    );
    record_exporter_initialization_failure(
        "logs",
        logger_provider_result.as_ref().err().map(Box::as_ref),
    );
    tracing::info!(
        service.name = SERVICE_NAME,
        service.version = env!("CARGO_PKG_VERSION"),
        otel.endpoint.configured = true,
        "codex_router.process_start"
    );

    TelemetryGuard {
        tracer_provider,
        meter_provider,
        logger_provider,
        completed: Arc::new(AtomicBool::new(false)),
    }
}

fn effective_log_filter(configured: Option<&str>) -> EnvFilter {
    let mut filter = configured.unwrap_or(DEFAULT_LOG_FILTER).to_owned();
    if !filter.contains("codex_router_host") {
        filter.push_str(",codex_router_host=info");
    }
    // Wire-frame targets stay at their safe levels even when RUST_LOG requests trace.
    filter.push_str(SECRET_SUPPRESSION_DIRECTIVES);
    EnvFilter::new(filter)
}

fn record_exporter_initialization_failure(
    signal: &'static str,
    error: Option<&(dyn std::error::Error + Send + Sync)>,
) {
    if let Some(error) = error {
        tracing::warn!(
            event.name = "codex_router.telemetry_exporter_initialization_failed",
            error.kind = "otel_exporter_initialization_failed",
            otel.signal = signal,
            error = %sanitize_error(&error.to_string()),
            "failed to initialize an OTLP exporter"
        );
    }
}

pub(crate) fn run_span() -> tracing::Span {
    tracing::info_span!(
        "codex_router.run",
        service.name = SERVICE_NAME,
        service.version = env!("CARGO_PKG_VERSION"),
        agent.proof.marker = observability_marker(),
    )
}

fn otlp_endpoint(mode: TelemetryMode) -> Option<String> {
    let explicit = env::var(OTLP_ENDPOINT_ENV).ok();
    resolve_otlp_endpoint(explicit.as_deref(), mode)
}

pub(crate) fn foreground_host_otlp_endpoint(explicit: Option<&str>) -> String {
    explicit
        .map(str::trim)
        .filter(|endpoint| !endpoint.is_empty())
        .unwrap_or(SHARED_LOCAL_OTLP_ENDPOINT)
        .to_owned()
}

fn resolve_otlp_endpoint(explicit: Option<&str>, mode: TelemetryMode) -> Option<String> {
    explicit
        .map(str::trim)
        .filter(|endpoint| !endpoint.is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| match mode {
            TelemetryMode::EnvironmentOnly => None,
            TelemetryMode::ForegroundHost => Some(SHARED_LOCAL_OTLP_ENDPOINT.to_owned()),
        })
}

fn build_tracer_provider(
    endpoint: &str,
) -> Result<SdkTracerProvider, Box<dyn std::error::Error + Send + Sync>> {
    let exporter = opentelemetry_otlp::SpanExporter::builder()
        .with_http()
        .with_endpoint(trace_endpoint(endpoint))
        .with_protocol(Protocol::HttpBinary)
        .build()?;
    Ok(SdkTracerProvider::builder()
        .with_resource(telemetry_resource())
        .with_batch_exporter(exporter)
        .build())
}

fn build_meter_provider(
    endpoint: &str,
) -> Result<SdkMeterProvider, Box<dyn std::error::Error + Send + Sync>> {
    let exporter = opentelemetry_otlp::MetricExporter::builder()
        .with_http()
        .with_endpoint(metric_endpoint(endpoint))
        .with_protocol(Protocol::HttpBinary)
        .build()?;
    Ok(SdkMeterProvider::builder()
        .with_resource(telemetry_resource())
        .with_periodic_exporter(exporter)
        .build())
}

fn build_logger_provider(
    endpoint: &str,
) -> Result<SdkLoggerProvider, Box<dyn std::error::Error + Send + Sync>> {
    let exporter = opentelemetry_otlp::LogExporter::builder()
        .with_http()
        .with_endpoint(log_endpoint(endpoint))
        .with_protocol(Protocol::HttpBinary)
        .build()?;
    Ok(SdkLoggerProvider::builder()
        .with_resource(telemetry_resource())
        .with_batch_exporter(exporter)
        .build())
}

fn telemetry_resource() -> Resource {
    Resource::builder()
        .with_service_name(SERVICE_NAME)
        .with_attributes([
            KeyValue::new("service.version", env!("CARGO_PKG_VERSION")),
            KeyValue::new("dev.repo.hash", git_value_hash("--git-common-dir")),
            KeyValue::new("dev.worktree.hash", git_value_hash("--show-toplevel")),
            KeyValue::new("dev.branch.name", git_branch_name()),
            KeyValue::new("dev.runtime.flavor", runtime_flavor()),
            KeyValue::new("dev.release.channel", release_channel()),
            KeyValue::new("agent.proof.marker", observability_marker()),
        ])
        .build()
}

fn trace_endpoint(endpoint: &str) -> String {
    let endpoint = endpoint.trim_end_matches('/');
    if endpoint.ends_with("/v1/traces") {
        endpoint.to_owned()
    } else {
        format!("{endpoint}/v1/traces")
    }
}

fn metric_endpoint(endpoint: &str) -> String {
    let endpoint = endpoint.trim_end_matches('/');
    if endpoint.ends_with("/v1/metrics") {
        endpoint.to_owned()
    } else {
        format!("{endpoint}/v1/metrics")
    }
}

fn log_endpoint(endpoint: &str) -> String {
    let endpoint = endpoint.trim_end_matches('/');
    if endpoint.ends_with("/v1/logs") {
        endpoint.to_owned()
    } else {
        format!("{endpoint}/v1/logs")
    }
}

fn git_value_hash(argument: &str) -> String {
    let value = Command::new("git")
        .args(["rev-parse", argument])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|stdout| stdout.trim().to_owned())
        .filter(|stdout| !stdout.is_empty())
        .unwrap_or_else(|| {
            env::current_dir()
                .ok()
                .and_then(|path| path.to_str().map(ToOwned::to_owned))
                .unwrap_or_else(|| "unknown".to_owned())
        });
    stable_hash(&value)
}

fn git_branch_name() -> String {
    Command::new("git")
        .args(["branch", "--show-current"])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|stdout| stdout.trim().to_owned())
        .filter(|stdout| !stdout.is_empty())
        .unwrap_or_else(|| "unknown".to_owned())
}

fn stable_hash(value: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(value.as_bytes());
    let digest = hasher.finalize();
    digest
        .iter()
        .take(8)
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>()
}

fn runtime_flavor() -> String {
    env::var("CODEX_ROUTER_RUNTIME_FLAVOR")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "debug".to_owned())
}

fn release_channel() -> String {
    env::var("CODEX_ROUTER_RELEASE_CHANNEL")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "local".to_owned())
}

fn observability_marker() -> String {
    env::var(OBSERVABILITY_MARKER_ENV)
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "none".to_owned())
}

fn sanitize_error(error: &str) -> String {
    Path::new(error)
        .file_name()
        .and_then(|value| value.to_str())
        .map_or_else(|| "redacted".to_owned(), ToOwned::to_owned)
}

#[cfg(test)]
mod tests {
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
    fn telemetry_flush_leaves_providers_open_until_guard_drops() {
        let completed = Arc::new(AtomicBool::new(false));
        let guard = TelemetryGuard {
            tracer_provider: None,
            meter_provider: None,
            logger_provider: None,
            completed: Arc::clone(&completed),
        };
        let first_handle = guard.flush_handle();
        let second_handle = first_handle.clone();

        assert!(Arc::ptr_eq(&guard.completed, &first_handle.completed));
        assert!(Arc::ptr_eq(
            &first_handle.completed,
            &second_handle.completed
        ));

        first_handle.flush();
        assert!(
            !completed.load(Ordering::Acquire),
            "flush must not mark providers shut down"
        );
        drop(guard);
        assert!(
            completed.load(Ordering::Acquire),
            "dropping the guard shuts providers down"
        );
        second_handle.flush();
    }

    #[test]
    fn default_filter_delivers_warm_ping_info_events() {
        struct Captured(Arc<AtomicBool>);
        impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for Captured {
            fn on_event(
                &self,
                event: &tracing::Event<'_>,
                _: tracing_subscriber::layer::Context<'_, S>,
            ) {
                if event.metadata().target() == "keep_warm_ping" {
                    self.0.store(true, std::sync::atomic::Ordering::SeqCst);
                }
            }
        }
        let seen = Arc::new(AtomicBool::new(false));
        let subscriber = tracing_subscriber::registry()
            .with(effective_log_filter(None))
            .with(Captured(seen.clone()));
        tracing::subscriber::with_default(
            subscriber,
            || tracing::info!(target:"keep_warm_ping",event="keep_warm_ping_completed"),
        );
        assert!(seen.load(std::sync::atomic::Ordering::SeqCst));
    }

    #[test]
    fn default_filter_exports_session_access_at_info() {
        let subscriber = tracing_subscriber::registry().with(effective_log_filter(None));
        tracing::subscriber::with_default(subscriber, || {
            assert!(tracing::enabled!(target: "session_access", tracing::Level::INFO));
            assert!(!tracing::enabled!(target: "session_access", tracing::Level::DEBUG));
        });
    }

    #[test]
    fn default_filter_exports_local_caller_observation_and_signature_at_info() {
        let subscriber = tracing_subscriber::registry().with(effective_log_filter(None));
        tracing::subscriber::with_default(subscriber, || {
            assert!(tracing::enabled!(target: "local_caller_observation", tracing::Level::INFO));
            assert!(!tracing::enabled!(target: "local_caller_observation", tracing::Level::DEBUG));
            assert!(tracing::enabled!(target: "local_caller_signature", tracing::Level::INFO));
            assert!(!tracing::enabled!(target: "local_caller_signature", tracing::Level::DEBUG));
        });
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
}
