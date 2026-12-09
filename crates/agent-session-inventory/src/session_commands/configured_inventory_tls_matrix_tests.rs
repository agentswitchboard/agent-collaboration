//! pq-cryptography/DEL-03 V9: the configured inventory client negotiates
//! `X25519MLKEM768` when a source offers it and falls back to `X25519` or,
//! through a HelloRetryRequest, `secp256r1` when it does not.
//!
//! `with_test_root` builds the production client with one extra trust root and
//! nothing else. A fresh client serves every peer.
use super::*;
use crate::sessions::router_connection_registry::RouterConnectionRegistry;
use outbound_tls_peer_test_support::{KeyExchangeMatrix, PeerEndpoint, PeerReply};
use std::sync::Arc;

const SERVICE_EPOCH: &str = "019a0000-0000-7000-8000-000000000001";

fn profile_for(address: &str) -> Result<RouterConnectionProfile, String> {
    let mut registry = RouterConnectionRegistry::parse(
        &serde_json::json!({"version":1,"routers":[{
            "name":"TLS matrix source","connection":{
                "kind":"remote","serviceId":"00000000-0000-4000-8000-000000000001",
                "mcpUrl":address
            }
        }]})
        .to_string(),
    )
    .map_err(|error| format!("{error:?}"))?;
    Ok(registry.routers.remove(0))
}

async fn read_inventory(matrix: &KeyExchangeMatrix, endpoint: PeerEndpoint) -> Result<(), String> {
    let profile = profile_for(&endpoint.https_url("/mcp/session"))?;
    let root = reqwest::Certificate::from_der(matrix.identity().certificate_der())
        .map_err(|error| error.to_string())?;
    let client = HttpConfiguredInventoryClient::with_test_root(&profile, root)
        .map_err(|error| error.to_string())?;
    let inventory = client
        .inventory()
        .await
        .map_err(|error| error.to_string())?;
    if inventory.sequence != 7 || !inventory.endpoints.is_empty() {
        return Err(format!("unexpected inventory {inventory:?}"));
    }
    Ok(())
}

#[tokio::test]
async fn configured_inventory_reads_from_every_matrix_peer() {
    crate::test_support::install_tls_provider().unwrap();
    let reply = serde_json::json!({
        "jsonrpc":"2.0","id":1,
        "result":{
            "content":[],
            "structuredContent":{"serviceEpoch":SERVICE_EPOCH,"sequence":7,"endpoints":[]}
        }
    })
    .to_string();
    let matrix = KeyExchangeMatrix::start(
        &[b"h2", b"http/1.1"],
        Arc::new(move |_request| PeerReply::json(reply.clone())),
    )
    .await
    .unwrap();

    let proven = matrix
        .prove_each(|_mode, endpoint| read_inventory(&matrix, endpoint))
        .await
        .unwrap_or_else(|error| panic!("configured inventory client: {error}"));

    assert_eq!(proven.len(), 4);
    for case in &proven {
        assert_eq!(case.requests.len(), 1, "{:?}", case.mode);
        let request = &case.requests[0];
        assert_eq!(request.method, reqwest::Method::POST);
        assert_eq!(request.path_and_query, "/mcp/session");
        let posted: serde_json::Value = serde_json::from_slice(&request.body).unwrap();
        assert_eq!(posted["params"]["name"], "endpoints_list", "{posted}");
    }
}
