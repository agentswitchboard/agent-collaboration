//! pq/DEL-01 step 5: the compiled Worker's WebCrypto adapters answer the
//! pinned, independent known answers inside real workerd, with the
//! production-style non-extractable handle, and fail at ML-DSA when the
//! `webcrypto_modern_algorithms` flag is off.
use super::support::HeldClock;
use super::workerd_host::{WorkerdHost, workerd_control_http_client};
use collaboration_central_conformance::{
    crypto_port_known_answers::{
        HMAC_SHA512_CASES, ML_DSA_65_CASES, SEED_KEY_WRAP_CASES, WORKER_CUSTODY_CASES,
        WorkerKnownAnswerReport, require_every_case_passed, sign_ticket_transcript_with_fixed_seed,
        verify_foreign_ticket_transcript_signature,
    },
    ticket_v1_conformance::{
        TICKET_V1_CONFORMANCE_CASES, sign_pinned_ticket_token, verify_foreign_ticket_token,
    },
};
use collaboration_central_tokio::NativeMlDsa65;
use fleet_runtime_ports::MlDsa65Signature;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha512};
use std::{
    path::Path,
    sync::{Arc, atomic::AtomicI64},
};

const KNOWN_ANSWERS: &str = "/test-support/runtime-crypto/known-answers";
const SIGN_TICKET_TRANSCRIPT: &str = "/test-support/runtime-crypto/sign-ticket-transcript";
const VERIFY_TICKET_TRANSCRIPT: &str = "/test-support/runtime-crypto/verify-ticket-transcript";
const SIGN_TICKET_TOKEN: &str = "/test-support/runtime-crypto/sign-ticket-token";
const VERIFY_TICKET_TOKEN: &str = "/test-support/runtime-crypto/verify-ticket-token";

#[derive(Deserialize, Serialize)]
struct SignaturePayload {
    signature: Vec<u8>,
}

#[derive(Deserialize, Serialize)]
struct TicketTokenPayload {
    token: String,
}

#[derive(Deserialize)]
struct ForeignVerdict {
    failure: Option<String>,
}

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
        ("ticket-v1", TICKET_V1_CONFORMANCE_CASES, &report.ticket_v1),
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

/// Live bidirectional dual-host conformance (V1, F3):
/// - Tokio (`NativeMlDsa65`) signs → compiled `workerd` (`WorkerMlDsa65`) verifies;
/// - compiled `workerd` (`WorkerMlDsa65`, non-extractable handle) signs → Tokio verifies;
/// for both the raw ticket transcript and the full encoded v1 ticket token through
/// `workspace-capability-ticket`.
#[tokio::test]
async fn tokio_and_workerd_cross_verify_ml_dsa_65_signatures_and_v1_tickets_in_both_directions() {
    let clock = Arc::new(HeldClock(AtomicI64::new(1_861_920_000_000)));
    let host = WorkerdHost::open(clock).await.unwrap();
    let client = workerd_control_http_client();

    // 1. Raw transcript: Tokio signs -> workerd verifies.
    let tokio_sig = sign_ticket_transcript_with_fixed_seed(&NativeMlDsa65)
        .await
        .expect("Tokio signs pinned ticket transcript");
    let worker_verdict: ForeignVerdict = client
        .post(format!(
            "{}{VERIFY_TICKET_TRANSCRIPT}",
            host.public_origin()
        ))
        .json(&SignaturePayload {
            signature: tokio_sig.to_vec(),
        })
        .send()
        .await
        .expect("workerd verify-ticket-transcript request")
        .error_for_status()
        .expect("workerd verify-ticket-transcript status")
        .json()
        .await
        .expect("workerd verify-ticket-transcript body");
    assert_eq!(
        worker_verdict.failure, None,
        "workerd must accept Tokio's ML-DSA-65 signature"
    );

    // 2. Raw transcript: workerd signs -> Tokio verifies.
    let worker_sig_payload: SignaturePayload = client
        .get(format!("{}{SIGN_TICKET_TRANSCRIPT}", host.public_origin()))
        .send()
        .await
        .expect("workerd sign-ticket-transcript request")
        .error_for_status()
        .expect("workerd sign-ticket-transcript status")
        .json()
        .await
        .expect("workerd sign-ticket-transcript body");
    let worker_sig = MlDsa65Signature::try_from(worker_sig_payload.signature.as_slice())
        .expect("workerd returns a 3,309-byte ML-DSA-65 signature");
    assert_eq!(
        verify_foreign_ticket_transcript_signature(&NativeMlDsa65, &worker_sig).await,
        None,
        "Tokio must accept workerd's ML-DSA-65 signature"
    );

    // 3. Full v1 ticket token: Tokio signs -> workerd verifies through workspace-capability-ticket.
    let tokio_token = sign_pinned_ticket_token(&NativeMlDsa65)
        .await
        .expect("Tokio signs canonical v1 ticket token");
    let worker_token_verdict: ForeignVerdict = client
        .post(format!("{}{VERIFY_TICKET_TOKEN}", host.public_origin()))
        .json(&TicketTokenPayload {
            token: tokio_token.clone(),
        })
        .send()
        .await
        .expect("workerd verify-ticket-token request")
        .error_for_status()
        .expect("workerd verify-ticket-token status")
        .json()
        .await
        .expect("workerd verify-ticket-token body");
    assert_eq!(
        worker_token_verdict.failure, None,
        "workerd must verify Tokio's v1 ticket token through workspace-capability-ticket"
    );

    // 4. Full v1 ticket token: workerd signs -> Tokio verifies through workspace-capability-ticket.
    let worker_token_payload: TicketTokenPayload = client
        .get(format!("{}{SIGN_TICKET_TOKEN}", host.public_origin()))
        .send()
        .await
        .expect("workerd sign-ticket-token request")
        .error_for_status()
        .expect("workerd sign-ticket-token status")
        .json()
        .await
        .expect("workerd sign-ticket-token body");
    assert_eq!(
        verify_foreign_ticket_token(&NativeMlDsa65, &worker_token_payload.token).await,
        None,
        "Tokio must verify workerd's v1 ticket token through workspace-capability-ticket"
    );

    // 5. Negative cross-host control: tamper one signature bit (keeping canonical base64url)
    //    and confirm the other host's verifier refuses it.
    let tamper_signature_bit = |token: &str| {
        use base64::Engine as _;
        let mut wire = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(token)
            .expect("valid base64url token");
        *wire.last_mut().expect("non-empty wire") ^= 0x01;
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(wire)
    };
    let tampered_worker_token = tamper_signature_bit(&worker_token_payload.token);
    assert!(
        verify_foreign_ticket_token(&NativeMlDsa65, &tampered_worker_token)
            .await
            .is_some(),
        "Tokio must reject a signature-tampered workerd ticket token"
    );
    let tampered_tokio_verdict: ForeignVerdict = client
        .post(format!("{}{VERIFY_TICKET_TOKEN}", host.public_origin()))
        .json(&TicketTokenPayload {
            token: tamper_signature_bit(&tokio_token),
        })
        .send()
        .await
        .expect("workerd tampered verify-ticket-token request")
        .error_for_status()
        .expect("workerd tampered verify-ticket-token status")
        .json()
        .await
        .expect("workerd tampered verify-ticket-token body");
    assert!(
        tampered_tokio_verdict.failure.is_some(),
        "workerd must reject a signature-tampered Tokio ticket token"
    );

    host.close().await;
}
