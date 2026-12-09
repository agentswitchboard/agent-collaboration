//! pq-cryptography/DEL-03 V9: the Person Link client's one reqwest client, used
//! for its HTTPS calls and for the WebSocket upgrade, negotiates
//! `X25519MLKEM768` when Central offers it and falls back to `X25519` or,
//! through a HelloRetryRequest, `secp256r1` when it does not.
//!
//! The client is built by the production constructor through its public
//! `with_trusted_root`, so the only difference from production is the extra
//! trust anchor. A fresh client serves every peer.

use std::sync::Arc;

use futures_util::{SinkExt as _, StreamExt as _};
use outbound_tls_peer_test_support::{KeyExchangeMatrix, PeerEndpoint, PeerReply};
use reqwest_websocket::Message;
use router_clock::ManualClock;
use serde_json::json;

use crate::fleet_credential::CliWsUpgrade;
use crate::person_socket::{PersonSocket, upgrade};
use crate::test_support::fixture_authority::{
    ADMIN_AUDIENCE, CLIENT_ID, FixtureCredential, INITIAL_SECONDS, PUBLIC_ORIGIN,
};

use super::{FleetTarget, PersonLinkClient};

const LINK_SUBPROTOCOL: &str = "switchboard.v1";

fn client_trusting(matrix: &KeyExchangeMatrix) -> Result<PersonLinkClient, String> {
    let target = FleetTarget::from_json(
        &serde_json::to_vec(&json!({
            "issuer":"https://issuer.example.invalid",
            "organizationId":"019f0000-0000-7000-8000-00000000c801",
            "centralAdminAudience":ADMIN_AUDIENCE,
            "ownerFleetCliClientId":CLIENT_ID,
            "centralPublicOrigin":PUBLIC_ORIGIN,
        }))
        .map_err(|error| error.to_string())?,
    )
    .map_err(|error| error.to_string())?;
    let clock = Arc::new(ManualClock::new(
        chrono::DateTime::from_timestamp(INITIAL_SECONDS, 0).ok_or("clock start")?,
    ));
    let root = reqwest::Certificate::from_der(matrix.identity().certificate_der())
        .map_err(|error| error.to_string())?;
    PersonLinkClient::with_trusted_root(target, FixtureCredential::new(), clock, root)
        .map_err(|error| error.to_string())
}

async fn call_and_upgrade(
    matrix: &KeyExchangeMatrix,
    endpoint: PeerEndpoint,
) -> Result<(), String> {
    let client = client_trusting(matrix)?;
    let reply: serde_json::Value = client
        .http
        .get(endpoint.https_url("/v1/organizations"))
        .send()
        .await
        .map_err(|error| error.to_string())?
        .error_for_status()
        .map_err(|error| error.to_string())?
        .json()
        .await
        .map_err(|error| error.to_string())?;
    if reply != json!({"organizations":[]}) {
        return Err(format!("unexpected reply {reply}"));
    }

    let url = url::Url::parse(&endpoint.wss_url("/v1/organizations/ws/cli"))
        .map_err(|error| error.to_string())?;
    let credential = CliWsUpgrade {
        token: zeroize::Zeroizing::new("matrix-person-token".to_owned()),
        url,
    };
    let PersonSocket::Live(mut socket) = upgrade(&client.http, credential)
        .await
        .map_err(|error| error.to_string())?
    else {
        return Err("upgrade did not open a live socket".to_owned());
    };
    let frame = r#"{"call":"matrix"}"#.to_owned();
    socket
        .send(Message::Text(frame.clone()))
        .await
        .map_err(|error| error.to_string())?;
    match socket.next().await {
        Some(Ok(Message::Text(echoed))) if echoed == frame => Ok(()),
        other => Err(format!("expected the echo, got {other:?}")),
    }
}

#[tokio::test]
async fn person_link_client_calls_and_upgrades_against_every_matrix_peer() {
    switchboard_outbound_tls::install_post_quantum_tls_provider().unwrap();
    let matrix = KeyExchangeMatrix::start(
        &[b"http/1.1"],
        Arc::new(|request| {
            if request.headers.contains_key("upgrade") {
                PeerReply::WebSocketEchoSelecting {
                    subprotocol: LINK_SUBPROTOCOL,
                }
            } else {
                PeerReply::json(r#"{"organizations":[]}"#)
            }
        }),
    )
    .await
    .unwrap();

    let proven = matrix
        .prove_each(|_mode, endpoint| call_and_upgrade(&matrix, endpoint))
        .await
        .unwrap_or_else(|error| panic!("person link client: {error}"));

    assert_eq!(proven.len(), 4);
    for case in &proven {
        let paths: Vec<_> = case
            .requests
            .iter()
            .map(|request| request.path_and_query.as_str())
            .collect();
        assert_eq!(
            paths,
            ["/v1/organizations", "/v1/organizations/ws/cli"],
            "{:?}",
            case.mode
        );
        let offered = case.requests[1]
            .headers
            .get("sec-websocket-protocol")
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default();
        assert!(
            offered.contains(LINK_SUBPROTOCOL) && offered.contains("bearer.matrix-person-token"),
            "{offered}"
        );
    }
}
