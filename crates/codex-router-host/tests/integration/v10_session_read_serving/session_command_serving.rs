//! `mac-cutover/DEL-16` on the whole Host: its `/mcp/session` answers the session command tools
//! from the command owner the Host composed beside the read serving, over the same real Central,
//! machine link, ticket authority feed and HTTP as the read cases.

use serde_json::json;
use switchboard_session_calls::{
    BodyRangeRequest, CommandAction, CommandRequest, ReadContractVersion, RequestStatusRequest,
};

use super::read_client::{ReadAnswer, ticket_credential};
use super::stack::V10Stack;

const RENAME_REQUEST: &str = "019f0000-0000-7000-8000-00000000c0de";
const NEW_TITLE: &str = "renamed through the Host";

/// The owner manages the session's workspace, a role that drives sessions, so Central
/// signs their ticket's grant read-and-write and the Mac admits it as drive. That ticket renames
/// the workspace-bound seeded session through the Host's command owner, the request's status is
/// then on record as ended, and a body range read under the same ticket is answered.
#[tokio::test]
async fn a_central_issued_ticket_drives_a_workspace_session_through_the_host() {
    let mut stack = V10Stack::start().await;
    let ticket = ticket_credential(&stack.owner_ticket().await);
    stack.inspect_when_ready(&ticket).await;
    let address = stack.address();
    let address_json = serde_json::to_value(&address).expect("address");

    let rename = serde_json::to_value(CommandRequest {
        address: address.clone(),
        read_version: ReadContractVersion::SERVED,
        request_id: RENAME_REQUEST.parse().expect("request id"),
        display_alias: None,
        sender_sequence: None,
        expires_at_ms: u64::MAX,
        action: CommandAction::RenameSession {
            title: NEW_TITLE.to_owned(),
        },
    })
    .expect("command request");
    let renamed = answered_json(
        stack
            .reader
            .call("session_command_submit", &rename, Some(&ticket))
            .await
            .expect("submit exchange"),
    );
    assert_eq!(renamed["kind"], "answered", "{renamed}");
    assert_eq!(renamed["address"], address_json, "{renamed}");
    assert_eq!(renamed["requestId"], RENAME_REQUEST, "{renamed}");
    assert_eq!(renamed["ending"]["kind"], "renamed", "{renamed}");
    assert_eq!(renamed["ending"]["title"], NEW_TITLE, "{renamed}");

    let status = serde_json::to_value(RequestStatusRequest {
        address: address.clone(),
        read_version: ReadContractVersion::SERVED,
        request_id: RENAME_REQUEST.parse().expect("request id"),
    })
    .expect("status request");
    let status = answered_json(
        stack
            .reader
            .call("session_command_status", &status, Some(&ticket))
            .await
            .expect("status exchange"),
    );
    assert_eq!(status["kind"], "answered", "{status}");
    assert_eq!(status["outcome"]["kind"], "onRecord", "{status}");
    assert_eq!(status["outcome"]["standing"], "ended", "{status}");

    let range = serde_json::to_value(BodyRangeRequest {
        address,
        read_version: ReadContractVersion::SERVED,
        blob_id: "019f0000-0000-7000-8000-00000000b10b"
            .parse()
            .expect("blob id"),
        offset: 0,
        max_bytes: 1024.try_into().expect("bytes"),
    })
    .expect("body range request");
    let range = answered_json(
        stack
            .reader
            .call("session_command_body_range", &range, Some(&ticket))
            .await
            .expect("body range exchange"),
    );
    assert_eq!(
        range,
        json!({
            "kind": "ok",
            "address": address_json,
            "waitingPrompts": [],
            "body": {"kind": "notFound"},
        }),
    );
    stack.stop().await;
}

/// The tool's structured answer, after checking the HTTP exchange itself succeeded.
fn answered_json(answer: ReadAnswer) -> serde_json::Value {
    assert_eq!(
        (answer.status, answer.content_type.as_str()),
        (200, "application/json"),
        "{}",
        answer.body
    );
    answer.structured()
}
