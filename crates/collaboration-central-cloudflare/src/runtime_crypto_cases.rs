//! Test-bundle routes that run the runtime crypto known answers inside the
//! compiled Worker on its real WebCrypto adapters (pq/DEL-01, V1). The native
//! integration test owns the assertions; these routes only report outcomes.

use crate::runtime_crypto::{WorkerHmacSha512, WorkerMlDsa65, WorkerSeedKeyWrap, get_public_key};
use collaboration_central_conformance::{
    crypto_port_known_answers::{
        CryptoCaseOutcome, WORKER_CUSTODY_CASES, WORKER_GET_PUBLIC_KEY_DERIVES_PINNED_KEY,
        WORKER_PRIVATE_EXPORT_IS_REFUSED, WORKER_SAME_HANDLE_SIGNS,
        WORKER_SEED_KEY_IS_NON_EXTRACTABLE, WORKER_SYNTHETIC_KEY_EXPORTS_PINNED_FORMS,
        WorkerKnownAnswerReport, run_hmac_sha512_known_answers, run_ml_dsa_65_known_answers,
        run_seed_key_wrap_known_answers, sign_ticket_transcript_with_fixed_seed,
        verify_foreign_ticket_transcript_signature,
    },
    crypto_port_vectors as vectors,
    ticket_v1_conformance::{
        run_ticket_v1_conformance, sign_pinned_ticket_token, verify_foreign_ticket_token,
    },
};
use fleet_runtime_ports::{
    MlDsa65Seed, MlDsa65Signature, MlDsa65Signing, MlDsa65SigningKey, MlDsa65Verification,
    SignatureValidity,
};
use js_sys::{Object, Reflect, Uint8Array, futures::JsFuture};
use serde::{Deserialize, Serialize};
use worker::wasm_bindgen::{JsCast, JsValue};
use zeroize::Zeroizing;

const KNOWN_ANSWERS: &str = "/test-support/runtime-crypto/known-answers";
const SIGN_TICKET_TRANSCRIPT: &str = "/test-support/runtime-crypto/sign-ticket-transcript";
const VERIFY_TICKET_TRANSCRIPT: &str = "/test-support/runtime-crypto/verify-ticket-transcript";
const SIGN_TICKET_TOKEN: &str = "/test-support/runtime-crypto/sign-ticket-token";
const VERIFY_TICKET_TOKEN: &str = "/test-support/runtime-crypto/verify-ticket-token";

#[derive(Serialize)]
struct SignedTranscript {
    signature: Vec<u8>,
}

#[derive(Deserialize)]
struct ForeignSignature {
    signature: Vec<u8>,
}

#[derive(Deserialize, Serialize)]
struct TicketTokenPayload {
    token: String,
}

#[derive(Serialize)]
struct ForeignVerdict {
    failure: Option<String>,
}

pub(crate) async fn route(
    mut request: worker::Request,
) -> worker::Result<Result<worker::Response, worker::Request>> {
    match (request.method(), request.path().as_str()) {
        (worker::Method::Get, KNOWN_ANSWERS) => {
            worker::Response::from_json(&known_answer_report().await).map(Ok)
        }
        (worker::Method::Get, SIGN_TICKET_TRANSCRIPT) => {
            match sign_ticket_transcript_with_fixed_seed(&WorkerMlDsa65).await {
                Ok(signature) => worker::Response::from_json(&SignedTranscript {
                    signature: signature.to_vec(),
                })
                .map(Ok),
                Err(failure) => worker::Response::error(failure, 500).map(Ok),
            }
        }
        (worker::Method::Post, VERIFY_TICKET_TRANSCRIPT) => {
            let foreign: ForeignSignature = request.json().await?;
            let failure = match MlDsa65Signature::try_from(foreign.signature.as_slice()) {
                Ok(signature) => {
                    verify_foreign_ticket_transcript_signature(&WorkerMlDsa65, &signature).await
                }
                Err(_) => Some("signature is not 3,309 bytes".to_owned()),
            };
            worker::Response::from_json(&ForeignVerdict { failure }).map(Ok)
        }
        (worker::Method::Get, SIGN_TICKET_TOKEN) => {
            match sign_pinned_ticket_token(&WorkerMlDsa65).await {
                Ok(token) => worker::Response::from_json(&TicketTokenPayload { token }).map(Ok),
                Err(failure) => worker::Response::error(failure, 500).map(Ok),
            }
        }
        (worker::Method::Post, VERIFY_TICKET_TOKEN) => {
            let foreign: TicketTokenPayload = request.json().await?;
            let failure = verify_foreign_ticket_token(&WorkerMlDsa65, &foreign.token).await;
            worker::Response::from_json(&ForeignVerdict { failure }).map(Ok)
        }
        _ => Ok(Err(request)),
    }
}

async fn known_answer_report() -> WorkerKnownAnswerReport {
    WorkerKnownAnswerReport {
        runtime: runtime_user_agent(),
        ml_dsa_65: run_ml_dsa_65_known_answers(&WorkerMlDsa65, &WorkerMlDsa65).await,
        hmac_sha512: run_hmac_sha512_known_answers(&WorkerHmacSha512).await,
        seed_key_wrap: run_seed_key_wrap_known_answers(&WorkerSeedKeyWrap).await,
        worker_custody: worker_custody_outcomes().await,
        ticket_v1: run_ticket_v1_conformance(&WorkerMlDsa65, &WorkerMlDsa65).await,
    }
}

fn runtime_user_agent() -> String {
    Reflect::get(&js_sys::global(), &"navigator".into())
        .and_then(|navigator| Reflect::get(&navigator, &"userAgent".into()))
        .ok()
        .and_then(|agent| agent.as_string())
        .unwrap_or_else(|| "unknown".to_owned())
}

fn subtle() -> Result<web_sys::SubtleCrypto, String> {
    let global: web_sys::WorkerGlobalScope = js_sys::global().unchecked_into();
    global
        .crypto()
        .map(|crypto| crypto.subtle())
        .map_err(|_| "no crypto.subtle".to_owned())
}

fn ml_dsa_65_algorithm() -> Result<Object, String> {
    let object = Object::new();
    Reflect::set(&object, &"name".into(), &"ML-DSA-65".into())
        .map_err(|_| "algorithm object".to_owned())?;
    Ok(object)
}

async fn export(format: &str, key: &web_sys::CryptoKey) -> Result<Vec<u8>, JsValue> {
    let exported = JsFuture::from(
        subtle()
            .map_err(|failure| JsValue::from_str(&failure))?
            .export_key(format, key)?,
    )
    .await?;
    Ok(Uint8Array::new(&exported).to_vec())
}

/// Runs the custody checks on the production-style handle the adapter makes,
/// and the PKCS#8 equivalence on a separate synthetic extractable key.
async fn worker_custody_outcomes() -> Vec<CryptoCaseOutcome> {
    let seed = MlDsa65Seed::from_secret_bytes(Zeroizing::new(vectors::ML_DSA_65_FIXED_SEED));
    let handle = match WorkerMlDsa65.ml_dsa_65_signing_key_from_seed(&seed).await {
        Ok(handle) => handle,
        Err(failure) => {
            return WORKER_CUSTODY_CASES
                .iter()
                .map(|case| {
                    CryptoCaseOutcome::checked(case, Some(format!("signing key: {failure:?}")))
                })
                .collect();
        }
    };
    let key = handle.crypto_key();
    let mut outcomes = Vec::new();

    outcomes.push(CryptoCaseOutcome::checked(
        WORKER_SEED_KEY_IS_NON_EXTRACTABLE,
        match Reflect::get(key, &"extractable".into()).map(|value| value.as_bool()) {
            Ok(Some(false)) => None,
            other => Some(format!("extractable reads {other:?}")),
        },
    ));

    let mut exported = Vec::new();
    for format in ["jwk", "pkcs8", "raw-seed"] {
        if export(format, key).await.is_ok() {
            exported.push(format);
        }
    }
    outcomes.push(CryptoCaseOutcome::checked(
        WORKER_PRIVATE_EXPORT_IS_REFUSED,
        (!exported.is_empty()).then(|| format!("handle exported as {exported:?}")),
    ));

    outcomes.push(CryptoCaseOutcome::checked(
        WORKER_GET_PUBLIC_KEY_DERIVES_PINNED_KEY,
        (*handle.public_key() != vectors::ML_DSA_65_FIXED_SEED_PUBLIC_RAW)
            .then(|| "getPublicKey output differs from the pinned key".to_owned()),
    ));

    let signed = WorkerMlDsa65
        .sign_ml_dsa_65(&handle, vectors::TICKET_V1_SIGNED_MESSAGE)
        .await;
    outcomes.push(CryptoCaseOutcome::checked(
        WORKER_SAME_HANDLE_SIGNS,
        match signed {
            Ok(signature) => match WorkerMlDsa65
                .verify_ml_dsa_65(
                    &vectors::ML_DSA_65_FIXED_SEED_PUBLIC_RAW,
                    vectors::TICKET_V1_SIGNED_MESSAGE,
                    &signature,
                )
                .await
            {
                Ok(SignatureValidity::Valid) => None,
                other => Some(format!("signature from the handle: {other:?}")),
            },
            Err(failure) => Some(format!("sign: {failure:?}")),
        },
    ));

    outcomes.push(CryptoCaseOutcome::checked(
        WORKER_SYNTHETIC_KEY_EXPORTS_PINNED_FORMS,
        synthetic_extractable_key_exports().await.err(),
    ));

    outcomes
}

async fn synthetic_extractable_key_exports() -> Result<(), String> {
    let algorithm = ml_dsa_65_algorithm()?;
    let seed = Uint8Array::from(vectors::ML_DSA_65_FIXED_SEED.as_slice());
    let usages: js_sys::Array = [JsValue::from_str("sign")].into_iter().collect();
    let synthetic = JsFuture::from(
        subtle()?
            .import_key_with_object("raw-seed", &seed, &algorithm, true, &usages)
            .map_err(|_| "import synthetic key".to_owned())?,
    )
    .await
    .map_err(|_| "import synthetic key".to_owned())?
    .dyn_into::<web_sys::CryptoKey>()
    .map_err(|_| "synthetic key type".to_owned())?;
    let pkcs8 = export("pkcs8", &synthetic)
        .await
        .map_err(|_| "export synthetic pkcs8".to_owned())?;
    if pkcs8 != vectors::ML_DSA_65_FIXED_SEED_PKCS8_SEED_FORM {
        return Err("seed-form PKCS#8 differs from the pinned bytes".to_owned());
    }
    let public = get_public_key(&synthetic)
        .await
        .map_err(|_| "getPublicKey on the synthetic key".to_owned())?;
    let spki = export("spki", &public)
        .await
        .map_err(|_| "export spki".to_owned())?;
    if spki != vectors::ML_DSA_65_FIXED_SEED_SPKI {
        return Err("SPKI differs from the pinned bytes".to_owned());
    }
    Ok(())
}
