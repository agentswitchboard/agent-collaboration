//! pq-cryptography/DEL-03 V9: the quota reset provider's bounded HTTP client
//! negotiates `X25519MLKEM768` when the endpoint offers it and falls back to
//! `X25519` or, through a HelloRetryRequest, `secp256r1` when it does not.
//!
//! The provider is built by its own `from_validated_base_url`, the path the
//! production constructor takes, through `crate::outbound_http::client_builder`
//! with the matrix root registered. Every peer gets a freshly built provider.

use std::sync::Arc;

use codex_router_core::redaction::SecretString;
use outbound_tls_peer_test_support::{PeerEndpoint, PeerReply};

use super::super::{HttpLiveQuotaResetProvider, LiveResetAccountAuth};
use crate::outbound_http::test_trust::trusted_matrix;

const WEEKLY_USAGE: &str = r#"{"rate_limit":{"primary_window":{"used_percent":10,"reset_at":1,"limit_window_seconds":18000},"secondary_window":{"used_percent":30,"reset_at":2,"limit_window_seconds":604800}},"additional_rate_limits":[]}"#;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reset_provider_reads_weekly_headroom_from_every_matrix_peer() {
    let matrix = trusted_matrix(Arc::new(|_request| PeerReply::json(WEEKLY_USAGE))).await;

    let proven = matrix
        .prove_each(|_mode, endpoint: PeerEndpoint| async move {
            let provider =
                HttpLiveQuotaResetProvider::from_validated_base_url(endpoint.https_url(""))
                    .map_err(|error| error.to_string())?;
            let auth = LiveResetAccountAuth {
                access_token: SecretString::new("matrix-access"),
                chatgpt_account_id: "matrix-chatgpt-account".to_owned(),
            };
            match provider
                .fetch_weekly_remaining_percent(&auth)
                .await
                .map_err(|error| error.to_string())?
            {
                Some(70) => Ok(()),
                other => Err(format!("expected 70% weekly headroom, got {other:?}")),
            }
        })
        .await
        .unwrap_or_else(|error| panic!("quota reset provider: {error}"));

    assert_eq!(proven.len(), 4);
    for case in &proven {
        assert_eq!(case.requests.len(), 1, "{:?}", case.mode);
        assert_eq!(case.requests[0].path_and_query, "/api/codex/usage");
        assert_eq!(
            case.requests[0]
                .headers
                .get("chatgpt-account-id")
                .and_then(|value| value.to_str().ok()),
            Some("matrix-chatgpt-account")
        );
    }
}
