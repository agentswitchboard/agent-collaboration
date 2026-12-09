//! pq/DEL-01 step 4: the aws-lc-rs adapters answer the pinned, independent
//! known answers (Node WebCrypto, workerd and RFC 4231), not their own output.
use aws_lc_rs::{
    encoding::AsDer,
    signature::{KeyPair, ML_DSA_65_SIGNING, PqdsaKeyPair},
};
use collaboration_central_conformance::{
    crypto_port_known_answers::{
        HMAC_SHA512_CASES, ML_DSA_65_CASES, SEED_KEY_WRAP_CASES, require_every_case_passed,
        run_hmac_sha512_known_answers, run_ml_dsa_65_known_answers,
        run_seed_key_wrap_known_answers,
    },
    crypto_port_vectors as vectors,
    ticket_v1_conformance::{TICKET_V1_CONFORMANCE_CASES, run_ticket_v1_conformance},
};
use collaboration_central_tokio::{NativeHmacSha512, NativeMlDsa65, NativeSeedKeyWrap};

#[tokio::test]
async fn ml_dsa_65_adapter_meets_every_pinned_known_answer() {
    let outcomes = run_ml_dsa_65_known_answers(&NativeMlDsa65, &NativeMlDsa65).await;

    if let Err(problems) = require_every_case_passed(ML_DSA_65_CASES, &outcomes) {
        panic!("aws-lc-rs ML-DSA-65 known answers failed:\n{problems}");
    }
}

#[tokio::test]
async fn hmac_sha512_adapter_meets_rfc4231_and_refuses_every_tag_bit_flip() {
    let outcomes = run_hmac_sha512_known_answers(&NativeHmacSha512).await;

    if let Err(problems) = require_every_case_passed(HMAC_SHA512_CASES, &outcomes) {
        panic!("aws-lc-rs HMAC-SHA512 known answers failed:\n{problems}");
    }
}

#[tokio::test]
async fn seed_key_wrap_adapter_meets_the_pinned_envelope_and_refuses_tampering() {
    let outcomes = run_seed_key_wrap_known_answers(&NativeSeedKeyWrap).await;

    if let Err(problems) = require_every_case_passed(SEED_KEY_WRAP_CASES, &outcomes) {
        panic!("aws-lc-rs AES-256-GCM seed wrap known answers failed:\n{problems}");
    }
}

/// SPKI and seed-form PKCS#8 come from a separate synthetic aws-lc-rs key
/// pair, never from the adapter's handle, which exposes no private form.
#[test]
fn the_fixed_seed_derives_the_pinned_spki_and_seed_form_pkcs8_on_aws_lc_rs() {
    let synthetic = PqdsaKeyPair::from_seed(&ML_DSA_65_SIGNING, &vectors::ML_DSA_65_FIXED_SEED)
        .expect("aws-lc-rs accepts a 32-byte FIPS 204 seed");

    let spki = synthetic.public_key().as_der().expect("SPKI encodes");
    let pkcs8 = synthetic.to_pkcs8v1().expect("PKCS#8 encodes");

    assert_eq!(spki.as_ref(), vectors::ML_DSA_65_FIXED_SEED_SPKI);
    assert_eq!(
        pkcs8.as_ref(),
        vectors::ML_DSA_65_FIXED_SEED_PKCS8_SEED_FORM
    );
}

#[tokio::test]
async fn ticket_v1_conformance_passes_on_tokio_aws_lc_rs() {
    let outcomes = run_ticket_v1_conformance(&NativeMlDsa65, &NativeMlDsa65).await;

    if let Err(problems) = require_every_case_passed(TICKET_V1_CONFORMANCE_CASES, &outcomes) {
        panic!("Tokio ticket v1 conformance failed:\n{problems}");
    }
}
