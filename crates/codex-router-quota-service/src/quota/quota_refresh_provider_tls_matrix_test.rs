//! pq-cryptography/DEL-03 V9: the quota refresh provider's HTTP client, which
//! serves both the OpenAI usage endpoints and the Claude usage fetcher,
//! negotiates `X25519MLKEM768` when the endpoint offers it and falls back to
//! `X25519` or, through a HelloRetryRequest, `secp256r1` when it does not.
//!
//! Each provider is built by its own constructor, through
//! `crate::outbound_http::client_builder`, with the matrix root registered.
//! Every peer gets a freshly built provider.

use std::sync::Arc;
use std::time::Duration;

use codex_router_core::ids::AccountId;
use codex_router_core::provider::Provider;
use codex_router_core::redaction::SecretString;
use outbound_tls_peer_test_support::{PeerEndpoint, PeerReply, ProvenCase};

use super::{HttpQuotaRefreshProvider, QuotaRefreshProvider, QuotaRefreshProviderRequest};
use crate::outbound_http::test_trust::trusted_matrix;

const OPENAI_USAGE: &str = r#"{"rate_limit":{"primary_window":{"used_percent":10,"reset_at":1,"limit_window_seconds":18000},"secondary_window":{"used_percent":40,"reset_at":2,"limit_window_seconds":604800}},"additional_rate_limits":[]}"#;
const CLAUDE_USAGE: &str = r#"{"five_hour":{"utilization":25,"resets_at":"2026-10-01T00:00:00Z"},"seven_day":{"utilization":80,"resets_at":null}}"#;

fn usage_endpoints() -> outbound_tls_peer_test_support::PeerApplication {
    Arc::new(|request| match request.path_and_query.as_str() {
        "/api/codex/usage" => PeerReply::json(OPENAI_USAGE),
        "/api/codex/rate-limit-reset-credits" => PeerReply::json(r#"{"credits":[]}"#),
        "/api/oauth/usage" => PeerReply::json(CLAUDE_USAGE),
        // Each test asserts the paths it expects, so an unknown path fails there.
        _ => PeerReply::json(r#"{"error":"unknown path"}"#),
    })
}

fn request_paths(case: &ProvenCase) -> Vec<&str> {
    case.requests
        .iter()
        .map(|request| request.path_and_query.as_str())
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn openai_quota_refresh_reads_usage_and_reset_credits_from_every_matrix_peer() {
    let matrix = trusted_matrix(usage_endpoints()).await;

    let proven = matrix
        .prove_each(|_mode, endpoint: PeerEndpoint| async move {
            let provider = HttpQuotaRefreshProvider::new_with_timeout(Duration::from_secs(10))
                .map_err(|error| error.to_string())?;
            let response = provider
                .fetch_quota(QuotaRefreshProviderRequest::new(
                    AccountId::new("matrix-account").map_err(|error| format!("{error:?}"))?,
                    "matrix account",
                    "responses",
                    endpoint.https_url(""),
                    SecretString::new("matrix-access"),
                    Some("matrix-chatgpt-account"),
                ))
                .await
                .map_err(|error| error.to_string())?;
            if response.windows.len() == 2 {
                Ok(())
            } else {
                Err(format!(
                    "expected two windows, got {}",
                    response.windows.len()
                ))
            }
        })
        .await
        .unwrap_or_else(|error| panic!("OpenAI quota refresh provider: {error}"));

    assert_eq!(proven.len(), 4);
    for case in &proven {
        assert_eq!(
            request_paths(case),
            ["/api/codex/usage", "/api/codex/rate-limit-reset-credits"],
            "{:?}",
            case.mode
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn claude_quota_refresh_reads_usage_from_every_matrix_peer() {
    let matrix = trusted_matrix(usage_endpoints()).await;

    let proven = matrix
        .prove_each(|_mode, endpoint: PeerEndpoint| async move {
            let provider = HttpQuotaRefreshProvider::new_with_claude_usage_endpoint_for_test(
                Duration::from_secs(10),
                endpoint.https_url("/api/oauth/usage"),
            )
            .map_err(|error| error.to_string())?;
            let response = provider
                .fetch_quota(QuotaRefreshProviderRequest::new_for_provider(
                    Provider::Claude,
                    AccountId::new("matrix-claude").map_err(|error| format!("{error:?}"))?,
                    "matrix claude",
                    "claude_messages",
                    "unused-openai-base-url",
                    SecretString::new("matrix-claude-access"),
                    None,
                ))
                .await
                .map_err(|error| error.to_string())?;
            if response.windows.len() == 2 {
                Ok(())
            } else {
                Err(format!(
                    "expected two windows, got {}",
                    response.windows.len()
                ))
            }
        })
        .await
        .unwrap_or_else(|error| panic!("Claude quota fetcher: {error}"));

    assert_eq!(proven.len(), 4);
    for case in &proven {
        assert_eq!(request_paths(case), ["/api/oauth/usage"], "{:?}", case.mode);
        assert_eq!(
            case.requests[0]
                .headers
                .get("anthropic-beta")
                .and_then(|value| value.to_str().ok()),
            Some("oauth-2025-04-20")
        );
    }
}
