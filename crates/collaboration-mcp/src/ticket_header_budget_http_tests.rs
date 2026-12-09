//! F4 (`sessions/DEL-23`, PQ contract §2): the Router's MCP listener carries a canonical
//! signed 160-workspace ticket in `Authorization: SwitchboardTicket` alongside the normal MCP
//! headers. The header budget is a transport property, so this drives the real listener
//! (`collaboration_api_router` on `axum::serve`, loopback TCP) at `/mcp/session` and checks the
//! request reaches the Router's own handler chain instead of being refused at the HTTP layer
//! with `431 Request Header Fields Too Large`. Admitting the ticket to read sessions is the
//! read-serving deliverable's work: until it serves the scheme, the Router's authentication
//! refuses it with its own `401` and `WWW-Authenticate: Bearer`.

use aws_lc_rs::signature::{
    KeyPair, ML_DSA_65, ML_DSA_65_SIGNING, PqdsaKeyPair, UnparsedPublicKey,
};
use collaboration_protocol::McpEndpoint;
use reqwest::StatusCode;
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, WWW_AUTHENTICATE};
use serde_json::json;
use workspace_capability_ticket::{
    MAX_SWITCHBOARD_TICKET_BYTES, MAX_WORKSPACE_GRANTS, ML_DSA_65_SIGNATURE_BYTES, MachineId,
    OrganizationId, PersonId, TicketBody, TicketBuildError, TicketId, TicketKeyId, WorkspaceGrant,
    WorkspaceId, WorkspacePermissions,
};

use crate::api_test_harness::{ServedApi, TEST_PROTOCOL_VERSION, api_config, test_identity};

/// A UUIDv7 whose last two bytes are `tail`.
fn v7(tail: u16) -> [u8; 16] {
    let mut bytes = [
        0x01, 0x9f, 0x00, 0x00, 0x00, 0x00, 0x70, 0x00, 0x80, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00,
    ];
    let [high, low] = tail.to_be_bytes();
    bytes[14] = high;
    bytes[15] = low;
    bytes
}

fn grants(count: u16) -> Vec<WorkspaceGrant> {
    (1..=count)
        .map(|index| WorkspaceGrant {
            workspace_id: WorkspaceId::from_bytes(v7(0x1000 + index)).expect("workspace id"),
            permissions: WorkspacePermissions::ReadWrite,
            workspace_auth_epoch: u64::from(index),
            allowance_generation: u64::from(index) + 100,
        })
        .collect()
}

/// The ticket's fixed key, ticket, organization, person and machine ids.
fn ticket_ids() -> (TicketKeyId, TicketId, OrganizationId, PersonId, MachineId) {
    (
        TicketKeyId::from_bytes(v7(1)).expect("kid"),
        TicketId::from_bytes(v7(2)).expect("ticket id"),
        OrganizationId::from_bytes(v7(3)).expect("organization"),
        PersonId::from_bytes(v7(4)).expect("person"),
        MachineId::from_bytes(v7(5)).expect("machine"),
    )
}

fn body(grants: Vec<WorkspaceGrant>) -> Result<TicketBody, TicketBuildError> {
    let (kid, ticket_id, organization, person, machine) = ticket_ids();
    TicketBody::try_new(
        kid,
        ticket_id,
        organization,
        person,
        machine,
        1_800_000_000_000,
        1_800_000_300_000,
        1,
        1,
        grants,
    )
}

/// The worst-case ticket Central can issue: 160 read-write grants, signed with a real ML-DSA-65
/// key over the canonical v1 signed message, and checked against that key.
fn canonical_160_workspace_ticket() -> String {
    let body = body(grants(160)).expect("160 grants are within the cap");
    let key = PqdsaKeyPair::from_seed(&ML_DSA_65_SIGNING, &[42_u8; 32]).expect("key");
    let mut signature = [0_u8; ML_DSA_65_SIGNATURE_BYTES];
    key.sign(&body.signed_message(), &mut signature)
        .expect("sign");
    UnparsedPublicKey::new(&ML_DSA_65, key.public_key().as_ref())
        .verify(&body.signed_message(), &signature)
        .expect("the signature verifies");
    body.encode_signed_token(&signature)
}

/// An MCP `initialize` posted to `/mcp/session` with the normal MCP headers and `authorization`.
async fn initialize(api: &ServedApi, authorization: &str) -> reqwest::Result<reqwest::Response> {
    reqwest::Client::new()
        .post(api.url(McpEndpoint::Session))
        .header(CONTENT_TYPE, "application/json")
        .header(ACCEPT, "application/json, text/event-stream")
        .header("mcp-protocol-version", TEST_PROTOCOL_VERSION)
        .header(AUTHORIZATION, authorization)
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": TEST_PROTOCOL_VERSION,
                "capabilities": {},
                "clientInfo": {"name": "ticket-header-budget", "version": "1"}
            }
        }))
        .send()
        .await
}

/// The worst-case ticket header crosses the real loopback listener and reaches the Router's
/// authentication, which answers it itself; an oversized header is refused at the transport,
/// so the same check would see a 431 if the budget were too small.
#[tokio::test]
async fn a_canonical_160_workspace_ticket_header_crosses_the_mcp_session_listener() {
    let directory = tempfile::tempdir().expect("tempdir");
    let api = ServedApi::tcp(&api_config(test_identity().build(), directory.path())).await;
    let token = canonical_160_workspace_ticket();
    assert!(
        (11_000..=MAX_SWITCHBOARD_TICKET_BYTES).contains(&token.len()),
        "the worst-case token is {} bytes",
        token.len()
    );

    let response = initialize(&api, &format!("SwitchboardTicket {token}"))
        .await
        .expect("the listener answers the worst-case header");
    assert_ne!(
        response.status(),
        StatusCode::REQUEST_HEADER_FIELDS_TOO_LARGE,
        "the 160-workspace ticket must fit the listener's header budget"
    );
    assert_eq!(
        (
            response.status(),
            response
                .headers()
                .get(WWW_AUTHENTICATE)
                .and_then(|value| value.to_str().ok())
        ),
        (StatusCode::UNAUTHORIZED, Some("Bearer")),
        "the header reached the Router's own authentication intact"
    );

    let oversized = initialize(&api, &format!("SwitchboardTicket {}", "A".repeat(1 << 20))).await;
    assert!(
        oversized.as_ref().is_err()
            || oversized.as_ref().is_ok_and(|response| {
                response.status() == StatusCode::REQUEST_HEADER_FIELDS_TOO_LARGE
            }),
        "a header past the budget is refused at the transport: {oversized:?}"
    );
    api.stop().await;
}

/// A ticket for more workspaces than the cap cannot be built, so no larger header exists.
#[test]
fn a_ticket_past_160_workspaces_cannot_be_built() {
    let cap = u16::try_from(MAX_WORKSPACE_GRANTS).expect("cap");
    assert!(body(grants(cap)).is_ok());
    assert_eq!(
        body(grants(cap + 1)).err(),
        Some(TicketBuildError::InvalidGrantCount { count: 161 })
    );
}
