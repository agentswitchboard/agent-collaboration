//! Correction 4, V2: the real owner registry (`src/owned_contract_checks.rs`) reports each owner's
//! actual outcome on whole captured-shape frames, through the edge checker the part tests and the
//! live recording checker use. The cases are the Verifier's probes, as frame mutations: no stand-in
//! codec decides any of them.

use codex_router_test_support::node_taps::{
    AcpPeer, CheckInput, ConnectionId, ConnectionLedger, EdgeConformance, EdgeDefinitions,
    OutsideEdge, OwnedCodecs, ProtocolRole, RecordLayer, Violation,
};
use serde_json::{Value, json};

#[expect(
    clippy::expect_used,
    reason = "test fixture: a registry naming a contract the checker lacks must fail the test"
)]
fn real_owners() -> OwnedCodecs {
    OwnedCodecs::from_owner_registry(
        crate::owned_contract_checks::round_trips(),
        crate::owned_contract_checks::verdicts(),
    )
    .expect("every listed contract is a Router contract")
}

/// Checks frames on one connection of `edge`, each `(sender, frame)`, with the real owners.
fn check(
    edge: OutsideEdge,
    peer: Option<AcpPeer>,
    frames: &[(ProtocolRole, Value)],
) -> Vec<EdgeConformance> {
    let codecs = real_owners();
    let connection = ConnectionId("case".to_owned());
    let mut ledger = ConnectionLedger::default();
    if let Some(peer) = peer {
        ledger.declare_peer(&connection, peer);
    }
    frames
        .iter()
        .map(|(sender, raw)| {
            EdgeDefinitions::shared().check(
                &CheckInput {
                    edge,
                    connection: &connection,
                    sender: *sender,
                    layer: &RecordLayer::WireFrame,
                    answers: None,
                    raw,
                    codecs: &codecs,
                },
                &mut ledger,
            )
        })
        .collect()
}

fn violations(result: &EdgeConformance) -> Vec<Violation> {
    result
        .leaves()
        .filter_map(|leaf| match leaf {
            EdgeConformance::Violations { violations, .. } => Some(violations.clone()),
            _ => None,
        })
        .flatten()
        .collect()
}

fn n9_session_new(meta: Value) -> EdgeConformance {
    check(
        OutsideEdge::AcpServedN9,
        None,
        &[
            (
                ProtocolRole::Client,
                json!({"jsonrpc": "2.0", "id": 1, "method": "session/new",
                    "params": {"cwd": "/work", "mcpServers": []}}),
            ),
            (
                ProtocolRole::Server,
                json!({"jsonrpc": "2.0", "id": 1, "result": {"sessionId": "session-1", "_meta": meta}}),
            ),
        ],
    )
    .remove(1)
}

/// The capability report N9 sends today (from the N9 tap capture).
fn captured_capabilities() -> Value {
    json!({"load": false, "resume": false, "close": false, "list": false, "fork": false, "steer": false,
        "queue": null, "modes": false, "configOptions": false, "elicitation": false,
        "usage": false, "promptContent": {"image": false, "audio": false, "embeddedContext": false},
        "authStatus": {"kind": "notReported"}})
}

#[test]
fn the_real_session_result_owner_accepts_its_shape_and_rejects_history_unavailable() {
    let accepted =
        n9_session_new(json!({"sessionProfile": {"capabilities": captured_capabilities()}}));
    let rejected = n9_session_new(json!({"sessionProfile": {
        "capabilities": captured_capabilities(), "historyUnavailable": false}}));

    assert!(violations(&accepted).is_empty(), "{accepted:?}");
    assert!(
        violations(&rejected)
            .iter()
            .any(|violation| violation.keyword == "routerCodec"
                && violation.instance_path == "/result/_meta"),
        "{rejected:?}"
    );
}
