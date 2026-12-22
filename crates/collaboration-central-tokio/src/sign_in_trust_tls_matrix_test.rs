//! pq-cryptography/DEL-03 V9: Central's issuer-key fetch negotiates
//! `X25519MLKEM768` when the sign-in issuer offers it and falls back to
//! `X25519` or, through a HelloRetryRequest, `secp256r1` when it does not.
//!
//! The trust is built by `new`'s own builder with one extra root, and the keys
//! are read through the production `NativeSignInKeys` source. Every peer gets
//! a freshly built trust.

use std::sync::Arc;

use collaboration_central_core::SignInTrustSettings;
use fleet_runtime_ports::IssuerKeySource as _;
use outbound_tls_peer_test_support::{KeyExchangeMatrix, PeerEndpoint, PeerReply};

use super::{NativeSignInKeys, NativeSignInTrust};

fn jwks() -> String {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    let keys = (1u8..=3)
        .map(|n| {
            serde_json::json!({
                "kid":format!("019f0000-0000-7000-8000-00000000aa0{n}"),
                "kty":"AKP","alg":"ML-DSA-65","use":"sig",
                "pub":URL_SAFE_NO_PAD.encode([n;fleet_runtime_ports::ML_DSA_65_PUBLIC_KEY_BYTES])
            })
        })
        .collect::<Vec<_>>();
    serde_json::json!({"keys":keys,"key_set_order":{"restore_epoch":0,"generation":1}}).to_string()
}

fn settings(jwks_url: String) -> SignInTrustSettings {
    SignInTrustSettings {
        issuer: "https://sign-in.example.invalid".into(),
        audience: "https://central.example.invalid/identity".into(),
        admin_audience: "https://central.example.invalid/admin".into(),
        web_link_audience: "https://central.example.invalid/ws-web".into(),
        cli_link_audience: "https://central.example.invalid/ws-cli".into(),
        allowed_web_origin: "https://sign-in.example.invalid".into(),
        machine_audience: "https://central.example.invalid/machine".into(),
        public_origin: "https://central.example.invalid".into(),
        jwks_url,
        service_id: None,
    }
}

async fn fetch_keys(matrix: &KeyExchangeMatrix, endpoint: PeerEndpoint) -> Result<(), String> {
    let root = reqwest::Certificate::from_der(matrix.identity().certificate_der())
        .map_err(|error| error.to_string())?;
    let trust = NativeSignInTrust::also_trusting(settings(endpoint.https_url("/jwks")), root)
        .map_err(|error| error.to_string())?;
    let keys = NativeSignInKeys {
        client: trust.client.clone(),
        source: trust.settings().jwks_url.clone(),
    };
    let fetched = keys
        .fetch_issuer_keys()
        .await
        .map_err(|error| format!("{error:?}"))?;
    if fetched.body == jwks().as_bytes() {
        Ok(())
    } else {
        Err(format!(
            "issuer keys changed in transit: {}",
            String::from_utf8_lossy(&fetched.body)
        ))
    }
}

#[tokio::test]
async fn issuer_key_fetch_reads_keys_from_every_matrix_peer() {
    crate::test_support::install_tls_provider().unwrap();
    let matrix = KeyExchangeMatrix::start(
        &[b"h2", b"http/1.1"],
        Arc::new(|_request| PeerReply::json(jwks())),
    )
    .await
    .unwrap();

    let proven = matrix
        .prove_each(|_mode, endpoint| fetch_keys(&matrix, endpoint))
        .await
        .unwrap_or_else(|error| panic!("issuer key fetch: {error}"));

    assert_eq!(proven.len(), 4);
    for case in &proven {
        assert_eq!(case.requests.len(), 1, "{:?}", case.mode);
        assert_eq!(case.requests[0].path_and_query, "/jwks");
    }
}
