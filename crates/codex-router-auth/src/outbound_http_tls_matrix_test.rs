//! pq-cryptography/DEL-03 V9: every outbound HTTP client this crate builds
//! negotiates `X25519MLKEM768` when the provider's endpoint offers it and falls
//! back to `X25519` or, through a HelloRetryRequest, `secp256r1` when it does
//! not.
//!
//! Each test drives one production constructor, pointed at a local peer by the
//! constructor's existing test endpoint, with the peer's root registered
//! through [`super::test_trust`]. Every peer gets a freshly built client, so no
//! key-share hint carries over. Blocking clients run on a blocking thread, as
//! the Router runs them.

use std::sync::Arc;
use std::time::Duration;

use codex_router_core::ids::AccountId;
use codex_router_core::redaction::SecretString;
use outbound_tls_peer_test_support::{KeyExchangeMatrix, PeerEndpoint, PeerReply};
use tokio_util::sync::CancellationToken;

use crate::claude_oauth::{AccountLoginFlow, ClaudeOAuthLoginFlow, ClaudeOAuthRefreshClient};
use crate::live_quota::{LiveQuotaClient, usage_auth_from_auth_text};
use crate::openai_oauth::OpenAiOAuthDeviceLoginClient;
use crate::resolver::{CredentialRefreshClient, OpenAiOAuthRefreshClient};

const CLAUDE_TOKEN_REPLY: &str =
    r#"{"access_token":"claude-access","refresh_token":"claude-refresh","expires_in":3600}"#;

/// Starts the four peers answering every path this crate calls, trusts their
/// root, and installs the provider every process entry installs first.
async fn provider_endpoint_matrix() -> KeyExchangeMatrix {
    switchboard_outbound_tls::install_post_quantum_tls_provider()
        .expect("post-quantum provider installs");
    let matrix = KeyExchangeMatrix::start(
        &[b"h2", b"http/1.1"],
        Arc::new(|request| match request.path_and_query.as_str() {
            "/api/accounts/deviceauth/usercode" => PeerReply::json(
                r#"{"device_auth_id":"device-auth","user_code":"ABCD-EFGH","interval":"5"}"#,
            ),
            "/oauth/token" => PeerReply::json(r#"{"access_token":"renewed"}"#),
            "/v1/oauth/token" => PeerReply::json(CLAUDE_TOKEN_REPLY),
            "/api/codex/usage" => PeerReply::json("{}"),
            // Each test asserts the one path it expects, so an unknown path fails there.
            _ => PeerReply::json(r#"{"error":"unknown path"}"#),
        }),
    )
    .await
    .expect("matrix peers start");
    let root = reqwest::Certificate::from_der(matrix.identity().certificate_der())
        .expect("matrix root parses");
    super::test_trust::register_root(root);
    matrix
}

async fn on_blocking_thread<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| error.to_string())?
}

fn assert_each_mode_posted_once_to(
    proven: &[outbound_tls_peer_test_support::ProvenCase],
    path: &str,
) {
    assert_eq!(proven.len(), 4);
    for case in proven {
        let paths: Vec<_> = case
            .requests
            .iter()
            .map(|request| request.path_and_query.as_str())
            .collect();
        assert_eq!(paths, [path], "{:?}", case.mode);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn openai_device_login_requests_a_user_code_from_every_matrix_peer() {
    let matrix = provider_endpoint_matrix().await;

    let proven = matrix
        .prove_each(|_mode, endpoint: PeerEndpoint| async move {
            let client = OpenAiOAuthDeviceLoginClient::with_test_issuer(
                endpoint.https_url(""),
                Duration::from_secs(5),
            );
            let code = client
                .request_user_code(&CancellationToken::new())
                .await
                .map_err(|error| format!("{error:?}"))?;
            if code.user_code() == "ABCD-EFGH" {
                Ok(())
            } else {
                Err(format!("unexpected user code {}", code.user_code()))
            }
        })
        .await
        .unwrap_or_else(|error| panic!("OpenAI device login client: {error}"));

    assert_each_mode_posted_once_to(&proven, "/api/accounts/deviceauth/usercode");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn openai_refresh_renews_through_every_matrix_peer() {
    let matrix = provider_endpoint_matrix().await;

    let proven = matrix
        .prove_each(|_mode, endpoint: PeerEndpoint| {
            on_blocking_thread(move || {
                let client = OpenAiOAuthRefreshClient::new_with_endpoint(
                    endpoint.https_url("/oauth/token"),
                    "matrix-client",
                );
                let bundle = client
                    .refresh_credentials(
                        &AccountId::new("matrix-account").map_err(|error| format!("{error:?}"))?,
                        &SecretString::new("matrix-refresh"),
                    )
                    .map_err(|error| format!("{error:?}"))?;
                match bundle.refresh_token().map(SecretString::expose_secret) {
                    Some("matrix-refresh") => Ok(()),
                    other => Err(format!("unexpected refresh token {other:?}")),
                }
            })
        })
        .await
        .unwrap_or_else(|error| panic!("OpenAI refresh client: {error}"));

    assert_each_mode_posted_once_to(&proven, "/oauth/token");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn claude_login_exchanges_its_code_with_every_matrix_peer() {
    let matrix = provider_endpoint_matrix().await;

    let proven = matrix
        .prove_each(|_mode, endpoint: PeerEndpoint| {
            on_blocking_thread(move || {
                let flow = ClaudeOAuthLoginFlow::with_test_issuer(
                    endpoint.https_url("/v1/oauth/token"),
                    "matrix-client",
                );
                let pending = flow.begin_login().map_err(|error| format!("{error:?}"))?;
                let authorize = reqwest::Url::parse(
                    &flow
                        .authorization_url(&pending)
                        .map_err(|error| format!("{error:?}"))?,
                )
                .map_err(|error| error.to_string())?;
                let state = authorize
                    .query_pairs()
                    .find_map(|(name, value)| (name == "state").then(|| value.into_owned()))
                    .ok_or("authorize URL carries no state")?;
                flow.finish_login(pending, &format!("matrix-code#{state}"))
                    .map(|_bundle| ())
                    .map_err(|error| format!("{error:?}"))
            })
        })
        .await
        .unwrap_or_else(|error| panic!("Claude login flow: {error}"));

    assert_each_mode_posted_once_to(&proven, "/v1/oauth/token");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn claude_refresh_renews_through_every_matrix_peer() {
    let matrix = provider_endpoint_matrix().await;

    let proven = matrix
        .prove_each(|_mode, endpoint: PeerEndpoint| {
            on_blocking_thread(move || {
                let client = ClaudeOAuthRefreshClient::with_test_issuer(
                    endpoint.https_url("/v1/oauth/token"),
                    "matrix-client",
                );
                client
                    .refresh_credentials(
                        &AccountId::new("matrix-account").map_err(|error| format!("{error:?}"))?,
                        &SecretString::new("matrix-refresh"),
                    )
                    .map(|_bundle| ())
                    .map_err(|error| format!("{error:?}"))
            })
        })
        .await
        .unwrap_or_else(|error| panic!("Claude refresh client: {error}"));

    assert_each_mode_posted_once_to(&proven, "/v1/oauth/token");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn live_quota_fetches_usage_from_every_matrix_peer() {
    let matrix = provider_endpoint_matrix().await;

    let proven = matrix
        .prove_each(|_mode, endpoint: PeerEndpoint| {
            on_blocking_thread(move || {
                let client = LiveQuotaClient::new(endpoint.https_url(""))
                    .map_err(|error| format!("{error:?}"))?;
                let auth =
                    usage_auth_from_auth_text(r#"{"tokens":{"access_token":"matrix-access"}}"#)
                        .map_err(|error| format!("{error:?}"))?;
                client
                    .fetch(&auth)
                    .map(|_usage| ())
                    .map_err(|error| format!("{error:?}"))
            })
        })
        .await
        .unwrap_or_else(|error| panic!("live quota client: {error}"));

    assert_each_mode_posted_once_to(&proven, "/api/codex/usage");
    for case in &proven {
        assert_eq!(
            case.requests[0]
                .headers
                .get("authorization")
                .and_then(|value| value.to_str().ok()),
            Some("Bearer matrix-access")
        );
    }
}
