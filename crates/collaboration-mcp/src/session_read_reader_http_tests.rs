//! Readers on the real `/mcp/session` listener (Reviewer R2 F1, F3): each logical reader holds
//! its own connection's pins (`session-stream/R52`), closing a reader releases them, and a
//! follow the authority cannot check now ends unavailable, not refused (`MAC-CUTOVER-DEL-15-PLAN`
//! §3.3).

use collaboration_protocol::McpEndpoint;
use reqwest::header::AUTHORIZATION;
use serde_json::{Value, json};
use switchboard_session_calls::{
    FollowRequest, FollowStart, MachineReadEnding, PageRequest, PageSelector, ReadContractVersion,
    SessionCallResponse, UnavailableReason,
};
use switchboard_session_read_service::ReadLimits;

use super::{ReadRig, structured, ticket};
use crate::read_ticket_fixture::{MACHINE, OWNER, ReadTicketFixture};

const MCP_SESSION_ID: &str = "mcp-session-id";

fn refused() -> Value {
    json!({"kind": "ending", "ending": {"kind": "refused"}})
}

/// The owner's ticket presented by the client that names MCP session `reader`.
fn as_reader(token: &str, reader: &str) -> Vec<(&'static str, String)> {
    vec![ticket(token), (MCP_SESSION_ID, reader.to_owned())]
}

/// The page under `page`'s pin older than its first item.
fn continuation(rig: &ReadRig, page: &Value) -> Value {
    serde_json::to_value(PageRequest {
        side_lease_id: None,
        address: rig.session.address().clone(),
        selector: PageSelector::OlderThan {
            pin_id: serde_json::from_value(page["body"]["pinId"].clone()).expect("pin id"),
            before: 1_u64.into(),
        },
        limit: 5.try_into().expect("limit"),
        max_bytes: (1_u32 << 20).try_into().expect("bytes"),
        read_version: ReadContractVersion::SERVED,
    })
    .expect("continuation")
}

/// R52: pins are per reader. Reader A's eight fresh pages fill its own connection, so its
/// ninth is refused, while reader B, the same person under another MCP session, reads its
/// first page and continues under its pin. With the Router's nine pins all held, B's next
/// fresh page is refused until A's client closes its MCP session: A's eight pins go at once,
/// and B reads a fresh page again.
#[tokio::test]
async fn each_reader_holds_its_own_pins_and_closing_one_releases_them() {
    // Arrange: eight pins a connection, nine in the whole Router.
    let limits = ReadLimits {
        pins_total: 9,
        ..ReadLimits::default()
    };
    let rig = ReadRig::open_configured(ReadTicketFixture::synced(160), None, limits).await;
    let token = ReadTicketFixture::ticket(OWNER, 2);
    let (reader_a, reader_b) = (as_reader(&token, "reader-a"), as_reader(&token, "reader-b"));
    let fresh = rig.page_arguments();

    // Act and assert: A fills its own connection.
    for page in 1..=8 {
        let (_, _, body) = rig.call("session_read_page", &fresh, &reader_a).await;
        assert_eq!(structured(&body)["kind"], "ok", "page {page}: {body}");
    }
    let (_, _, ninth) = rig.call("session_read_page", &fresh, &reader_a).await;
    assert_eq!(structured(&ninth), refused(), "{ninth}");

    // B is another reader: its first page, and a continuation under its own pin.
    let (_, _, first) = rig.call("session_read_page", &fresh, &reader_b).await;
    let first = structured(&first);
    assert_eq!(first["kind"], "ok", "{first}");
    let (_, _, older) = rig
        .call("session_read_page", &continuation(&rig, &first), &reader_b)
        .await;
    assert_eq!(structured(&older)["kind"], "ok", "{older}");
    let (_, _, full) = rig.call("session_read_page", &fresh, &reader_b).await;
    assert_eq!(structured(&full), refused(), "all nine pins held: {full}");

    // Closing A releases its pins at once.
    let closed = rig
        .http
        .delete(rig.api.url(McpEndpoint::Session))
        .header(AUTHORIZATION, format!("SwitchboardTicket {token}"))
        .header(MCP_SESSION_ID, "reader-a")
        .send()
        .await
        .expect("DELETE");
    assert_eq!(closed.status().as_u16(), 204);
    let (_, _, after) = rig.call("session_read_page", &fresh, &reader_b).await;
    assert_eq!(structured(&after)["kind"], "ok", "{after}");
}

/// The output schema `/mcp/session` lists for `session_read_follow`.
async fn listed_follow_output_schema(rig: &ReadRig) -> Value {
    let list = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"});
    let (_, listed) = rig.api.post_to(McpEndpoint::Session, &list).await;
    listed["result"]["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .find(|tool| tool["name"] == "session_read_follow")
        .expect("follow is listed")["outputSchema"]
        .clone()
}

/// The result an SSE follow ended with: its last event's structured content.
fn follow_result(sse: &str) -> Value {
    let data = sse
        .lines()
        .filter_map(|line| line.strip_prefix("data: "))
        .next_back()
        .expect("an SSE event");
    serde_json::from_str::<Value>(data).expect("JSON-RPC")["result"]["structuredContent"].clone()
}

/// §3.3: a ticket the authority cannot check now gets, on follow as on every read tool, the
/// machine-wide unavailable ending as one JSON reply that names no session; a refused caller
/// still gets the follow's refused end frame. Both are what the follow's listed output schema
/// says it answers (Verifier F8).
#[tokio::test]
async fn a_follow_the_authority_cannot_check_now_is_unavailable_not_refused() {
    let rig =
        ReadRig::open_configured(ReadTicketFixture::unsynced(), None, ReadLimits::default()).await;
    let token = ReadTicketFixture::ticket(OWNER, 2);
    let follow = serde_json::to_value(FollowRequest {
        side_lease_id: None,
        address: rig.session.address().clone(),
        start: FollowStart::BaselineAsOf { as_of: None },
        max_bytes: (1_u32 << 20).try_into().expect("bytes"),
        read_version: ReadContractVersion::SERVED,
    })
    .expect("follow request");

    let (status, content_type, body) = rig
        .call("session_read_follow", &follow, &[ticket(&token)])
        .await;
    let (_, refused_type, refused_body) = rig.call("session_read_follow", &follow, &[]).await;

    assert_eq!((status, content_type.as_str()), (200, "application/json"));
    let unavailable: SessionCallResponse<()> = SessionCallResponse::PreTargetEnding {
        ending: MachineReadEnding::Unavailable {
            machine_id: MACHINE.parse().expect("machine"),
            reason: UnavailableReason::AuthorityUnavailable,
        },
    };
    assert_eq!(
        structured(&body),
        serde_json::to_value(unavailable).expect("ending")
    );
    let session = rig.session.address().session_id.as_str();
    assert!(!body.contains(session), "names no session: {body}");
    assert_eq!(refused_type, "text/event-stream");
    let refused_end = follow_result(&refused_body);
    assert_eq!(
        refused_end["end"],
        json!({"kind": "refused"}),
        "{refused_body}"
    );
    let schema = listed_follow_output_schema(&rig).await;
    let validator = jsonschema::validator_for(&schema).expect("follow output schema");
    for (reply, answer) in [
        ("unavailable", structured(&body)),
        ("refused end", refused_end),
    ] {
        assert!(
            validator.is_valid(&answer),
            "{reply} against the listed schema: {answer}"
        );
    }
}
