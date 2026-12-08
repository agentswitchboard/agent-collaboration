//! pq/DEL-01 step 5: the compiled Worker's WebCrypto adapters answer the
//! pinned, independent known answers inside real workerd, with the
//! production-style non-extractable handle, and fail at ML-DSA when the
//! `webcrypto_modern_algorithms` flag is off.
use super::support::HeldClock;
use super::workerd_host::{WorkerdHost, workerd_control_http_client};
use collaboration_central_conformance::crypto_port_known_answers::{
    HMAC_SHA512_CASES, ML_DSA_65_CASES, SEED_KEY_WRAP_CASES, WORKER_CUSTODY_CASES,
    WorkerKnownAnswerReport, require_every_case_passed,
};
use sha2::{Digest, Sha512};
use std::{
    path::Path,
    sync::{Arc, atomic::AtomicI64},
};

const KNOWN_ANSWERS: &str = "/test-support/runtime-crypto/known-answers";

/// Names the exact compiled test bundle the run loaded (F3, F11).
fn test_bundle_sha512() -> String {
    let wasm = Path::new(env!("CARGO_MANIFEST_DIR")).join("build-test-support/index_bg.wasm");
    let bytes = std::fs::read(&wasm).expect("the test bundle is built");
    Sha512::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The workerd the pinned loader runs (`verification/package.json`'s install).
fn effective_workerd_version() -> String {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../verification/node_modules/workerd/package.json");
    let package: serde_json::Value =
        serde_json::from_slice(&std::fs::read(manifest).expect("verification dependencies"))
            .expect("workerd package manifest");
    package["version"].as_str().unwrap_or("unknown").to_owned()
}

async fn known_answer_report(host: &WorkerdHost) -> WorkerKnownAnswerReport {
    let response = workerd_control_http_client()
        .get(format!("{}{KNOWN_ANSWERS}", host.public_origin()))
        .send()
        .await
        .expect("the known-answer route answers");
    assert_eq!(response.status(), 200, "known-answer route status");
    response.json().await.expect("a known-answer report")
}

#[tokio::test]
async fn worker_webcrypto_adapters_meet_every_pinned_known_answer() {
    let clock = Arc::new(HeldClock(AtomicI64::new(1_861_920_000_000)));
    let host = WorkerdHost::open(clock).await.unwrap();

    let report = known_answer_report(&host).await;

    eprintln!(
        "workerd {} ({:?}); test bundle index_bg.wasm sha512 {}; flags [webcrypto_modern_algorithms]",
        effective_workerd_version(),
        report.runtime,
        test_bundle_sha512()
    );
    let mut problems = Vec::new();
    for (suite, expected, outcomes) in [
        ("ml-dsa-65", ML_DSA_65_CASES, &report.ml_dsa_65),
        ("hmac-sha512", HMAC_SHA512_CASES, &report.hmac_sha512),
        ("seed-key-wrap", SEED_KEY_WRAP_CASES, &report.seed_key_wrap),
        (
            "worker-custody",
            WORKER_CUSTODY_CASES,
            &report.worker_custody,
        ),
    ] {
        if let Err(failure) = require_every_case_passed(expected, outcomes) {
            problems.push(format!("{suite}:\n{failure}"));
        }
    }
    host.close().await;
    assert!(
        problems.is_empty(),
        "WebCrypto known answers failed:\n{}",
        problems.join("\n")
    );
}

/// The flag-off run must fail at the ML-DSA algorithm itself, while the
/// AES-GCM and HMAC suites in the same run still pass.
#[tokio::test]
async fn worker_without_the_modern_webcrypto_flag_fails_at_ml_dsa_65() {
    let clock = Arc::new(HeldClock(AtomicI64::new(1_861_920_000_000)));
    let host = WorkerdHost::open_without_modern_webcrypto(clock)
        .await
        .unwrap();

    let report = known_answer_report(&host).await;
    host.close().await;

    let failure_of = |case: &str| {
        report
            .ml_dsa_65
            .iter()
            .find(|outcome| outcome.case == case)
            .and_then(|outcome| outcome.failure.clone())
    };
    assert_eq!(
        failure_of("ml-dsa-65.fixed-seed-derives-pinned-public-key").as_deref(),
        Some("signing key: UnsupportedKey"),
        "seed import must be refused without the flag"
    );
    assert_eq!(
        failure_of("ml-dsa-65.verifies-independent-workerd-signature").as_deref(),
        Some("expected Valid, observed Err(UnsupportedKey)"),
        "raw-public import must be refused without the flag"
    );
    require_every_case_passed(HMAC_SHA512_CASES, &report.hmac_sha512)
        .expect("HMAC still runs without the flag");
    require_every_case_passed(SEED_KEY_WRAP_CASES, &report.seed_key_wrap)
        .expect("AES-GCM still runs without the flag");
}
