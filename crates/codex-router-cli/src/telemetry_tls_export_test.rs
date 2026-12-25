//! The production OTLP exporters reach an HTTPS collector over the process's
//! post-quantum TLS provider, trusting the platform's roots.
//!
//! A child of this test binary builds the three production providers
//! (`build_tracer_provider`, `build_meter_provider`, `build_logger_provider`)
//! against each matrix peer and flushes one span, one metric and one log record.
//! The child's only trust for the peers is a process-local `SSL_CERT_FILE`, which
//! the exporter's platform-root source reads; no root is injected into a client.
//! A control child without that file must fail to export, so the peers are
//! trusted only through the platform-root source.

use std::process::Command;
use std::sync::Arc;

use opentelemetry::logs::{LogRecord as _, Logger as _, LoggerProvider as _};
use opentelemetry::metrics::MeterProvider as _;
use opentelemetry::trace::{Tracer as _, TracerProvider as _};
use outbound_tls_peer_test_support::{
    KeyExchangeMatrix, LocalTlsPeer, PeerKeyExchange, PeerReply, TlsPeerConfig,
};

use super::{build_logger_provider, build_meter_provider, build_tracer_provider};

const CHILD_ENDPOINTS: &str = "CODEX_ROUTER_OTLP_TLS_PROOF_ENDPOINTS";
const CHILD_DONE: &str = "otlp-tls-proof-exported";
const SIGNAL_PATHS: [&str; 3] = ["/v1/traces", "/v1/metrics", "/v1/logs"];

/// Runs in the child: exports one item of every signal to each endpoint, each
/// through a freshly built production provider (so each has fresh TLS state).
fn export_every_signal(endpoints: &str) {
    switchboard_outbound_tls::install_post_quantum_tls_provider().expect("TLS provider");
    for endpoint in endpoints.split(',') {
        let tracer_provider = build_tracer_provider(endpoint).expect("tracer provider");
        tracer_provider
            .tracer("tls-proof")
            .in_span("tls-proof", |_context| {});
        tracer_provider.force_flush().expect("trace export");
        tracer_provider.shutdown().expect("trace shutdown");

        let meter_provider = build_meter_provider(endpoint).expect("meter provider");
        meter_provider
            .meter("tls-proof")
            .u64_counter("tls_proof")
            .build()
            .add(1, &[]);
        meter_provider.force_flush().expect("metric export");
        meter_provider.shutdown().expect("metric shutdown");

        let logger_provider = build_logger_provider(endpoint).expect("logger provider");
        let logger = logger_provider.logger("tls-proof");
        let mut record = logger.create_log_record();
        record.set_body("tls-proof".into());
        logger.emit(record);
        logger_provider.force_flush().expect("log export");
        logger_provider.shutdown().expect("log shutdown");
    }
    println!("{CHILD_DONE}");
}

fn child_selector(test: &str) -> String {
    let module = module_path!()
        .split_once("::")
        .map_or(module_path!(), |(_crate_name, module)| module);
    format!("{module}::{test}")
}

#[test]
fn production_otlp_exporters_reach_every_matrix_peer_through_platform_roots() {
    if let Some(endpoints) = std::env::var_os(CHILD_ENDPOINTS) {
        export_every_signal(&endpoints.to_string_lossy());
        return;
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("peer runtime");
    let matrix = runtime
        .block_on(KeyExchangeMatrix::start(
            &[b"http/1.1"],
            Arc::new(|_request| PeerReply::empty_ok("application/x-protobuf")),
        ))
        .expect("matrix peers");
    let endpoints = matrix
        .peers()
        .map(|(_mode, peer)| peer.https_url(""))
        .collect::<Vec<_>>()
        .join(",");
    let trust = tempfile::tempdir().expect("trust directory");
    let platform_roots = trust.path().join("platform-roots.pem");
    std::fs::write(&platform_roots, matrix.identity().certificate_pem()).expect("roots file");

    // Control: with an unrelated root as the platform roots, the same exporters
    // refuse the peer, so nothing but the platform-root source trusts it.
    let unrelated_roots = trust.path().join("unrelated-roots.pem");
    std::fs::write(
        &unrelated_roots,
        outbound_tls_peer_test_support::PeerIdentity::generate()
            .expect("unrelated identity")
            .certificate_pem(),
    )
    .expect("unrelated roots file");
    let control_peer = runtime
        .block_on(LocalTlsPeer::start(
            TlsPeerConfig::http1(PeerKeyExchange::HybridOnly, matrix.identity().clone()),
            Arc::new(|_request| PeerReply::empty_ok("application/x-protobuf")),
        ))
        .expect("control peer");
    let control = Command::new(std::env::current_exe().expect("test binary"))
        .args([
            "--exact",
            &child_selector(
                "production_otlp_exporters_reach_every_matrix_peer_through_platform_roots",
            ),
            "--nocapture",
        ])
        .env(CHILD_ENDPOINTS, control_peer.https_url(""))
        .env("SSL_CERT_FILE", &unrelated_roots)
        .env_remove("SSL_CERT_DIR")
        .output()
        .expect("control child");
    let refused = runtime
        .block_on(control_peer.next_observation())
        .expect("control handshake observed");
    assert!(
        refused.handshake_error.is_some(),
        "an exporter trusted the peer without its root in the platform roots: {}",
        String::from_utf8_lossy(&control.stderr)
    );

    let exported = Command::new(std::env::current_exe().expect("test binary"))
        .args([
            "--exact",
            &child_selector(
                "production_otlp_exporters_reach_every_matrix_peer_through_platform_roots",
            ),
            "--nocapture",
        ])
        .env(CHILD_ENDPOINTS, &endpoints)
        .env("SSL_CERT_FILE", &platform_roots)
        .env_remove("SSL_CERT_DIR")
        .output()
        .expect("exporting child");
    assert!(
        exported.status.success() && String::from_utf8_lossy(&exported.stdout).contains(CHILD_DONE),
        "the child did not export every signal: {}",
        String::from_utf8_lossy(&exported.stderr)
    );

    // The child received every answer, so every handshake and request is queued.
    for (mode, peer) in matrix.peers() {
        let observations = peer.drain_observations();
        assert!(
            observations.len() >= SIGNAL_PATHS.len(),
            "{mode:?}: each signal's own client opens its own connection"
        );
        for observation in &observations {
            observation
                .expect_production_handshake(mode)
                .unwrap_or_else(|error| panic!("{mode:?}: {error}"));
        }
        let mut paths = std::collections::BTreeSet::new();
        for request in peer.drain_requests() {
            assert_eq!(request.method.as_str(), "POST", "{mode:?}");
            assert_eq!(
                request
                    .headers
                    .get("content-type")
                    .and_then(|value| value.to_str().ok()),
                Some("application/x-protobuf"),
                "{mode:?}"
            );
            assert!(!request.body.is_empty(), "{mode:?} sent an empty export");
            paths.insert(request.path_and_query);
        }
        assert_eq!(
            paths,
            SIGNAL_PATHS.map(str::to_owned).into_iter().collect(),
            "{mode:?}: every signal reaches the collector"
        );
    }
}

#[test]
fn default_filter_exports_only_the_listed_info_target_to_the_collector() {
    const CHILD: &str = "CODEX_ROUTER_SESSION_ACCESS_EXPORT_CHILD";
    const LISTED: &str = "session-access-export-witness";
    const UNLISTED: &str = "unlisted-export-witness";
    if std::env::var_os(CHILD).is_some() {
        switchboard_outbound_tls::install_post_quantum_tls_provider().expect("TLS provider");
        let guard = super::init_from_env(super::TelemetryMode::EnvironmentOnly);
        tracing::info!(target: "session_access", "{LISTED}");
        tracing::info!(target: "unlisted_export_target", "{UNLISTED}");
        guard.shutdown_handle().flush_and_shutdown();
        println!("{CHILD_DONE}");
        return;
    }

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("peer runtime");
    let identity = outbound_tls_peer_test_support::PeerIdentity::generate().expect("peer identity");
    let trust = tempfile::tempdir().expect("trust directory");
    let roots = trust.path().join("platform-roots.pem");
    std::fs::write(&roots, identity.certificate_pem()).expect("platform roots");
    let peer = runtime
        .block_on(LocalTlsPeer::start(
            TlsPeerConfig::http1(PeerKeyExchange::HybridOnly, identity),
            Arc::new(|_| PeerReply::empty_ok("application/x-protobuf")),
        ))
        .expect("local collector");
    let child = Command::new(std::env::current_exe().expect("test binary"))
        .args([
            "--exact",
            &child_selector("default_filter_exports_only_the_listed_info_target_to_the_collector"),
            "--nocapture",
        ])
        .env(CHILD, "1")
        .env(super::OTLP_ENDPOINT_ENV, peer.https_url(""))
        .env("SSL_CERT_FILE", &roots)
        .env_remove("SSL_CERT_DIR")
        .env_remove("RUST_LOG")
        .output()
        .expect("exporting child");
    assert!(
        child.status.success() && String::from_utf8_lossy(&child.stdout).contains(CHILD_DONE),
        "child did not run the export probe: {}",
        String::from_utf8_lossy(&child.stderr)
    );

    // OTLP binary strings are contiguous UTF-8. Count both markers across every log batch.
    let requests = peer.drain_requests();
    let occurrences = |marker: &str| {
        requests
            .iter()
            .filter(|request| request.path_and_query == "/v1/logs")
            .map(|request| {
                request
                    .body
                    .windows(marker.len())
                    .filter(|bytes| *bytes == marker.as_bytes())
                    .count()
            })
            .sum::<usize>()
    };
    assert_eq!(occurrences(LISTED), 1);
    assert_eq!(occurrences(UNLISTED), 0);
}
