//! `mac-cutover/DEL-16` on the whole Host: its `/mcp/session` answers the session command tools
//! from the command owner the Host composed beside the read serving, over the same real Central,
//! machine link, ticket authority feed and HTTP as the read cases.

use serde_json::json;
use switchboard_session_calls::{
    BodyRangeRequest, CommandAction, CommandRequest, ReadContractVersion,
};

use super::read_client::ticket_credential;
use super::stack::V10Stack;

/// A body range read under the owner's Central-issued ticket reaches the Host's command owner,
/// which looks the seeded session up and answers that it keeps no such body. Central issues
/// that ticket with read grants only (`ticket_issuance.rs`), so a command is the one refusal; a
/// read-and-write ticket's drive is proven at the package boundary in `collaboration-mcp`'s
/// integration target, since this stack's tickets come from that Central.
#[tokio::test]
async fn the_host_answers_the_command_tools_from_its_command_owner() {
    let mut stack = V10Stack::start().await;
    let ticket = ticket_credential(&stack.owner_ticket().await);
    stack.inspect_when_ready(&ticket).await;
    let address = stack.address();

    let range = serde_json::to_value(BodyRangeRequest {
        address: address.clone(),
        read_version: ReadContractVersion::FIRST,
        blob_id: "019f0000-0000-7000-8000-00000000b10b"
            .parse()
            .expect("blob id"),
        offset: 0,
        max_bytes: 1024.try_into().expect("bytes"),
    })
    .expect("body range request");
    let answer = stack
        .reader
        .call("session_command_body_range", &range, Some(&ticket))
        .await
        .expect("body range exchange");
    assert_eq!(
        (answer.status, answer.content_type.as_str()),
        (200, "application/json"),
        "{}",
        answer.body
    );
    assert_eq!(
        answer.structured(),
        json!({
            "kind": "ok",
            "address": serde_json::to_value(&address).expect("address"),
            "waitingPrompts": [],
            "body": {"kind": "notFound"},
        }),
        "{}",
        answer.body
    );

    let rename = serde_json::to_value(CommandRequest {
        address,
        read_version: ReadContractVersion::FIRST,
        request_id: "019f0000-0000-7000-8000-00000000c0de"
            .parse()
            .expect("request id"),
        display_alias: None,
        sender_sequence: None,
        expires_at_ms: u64::MAX,
        action: CommandAction::RenameSession {
            title: "not the ticket's to rename".to_owned(),
        },
    })
    .expect("command request");
    let answer = stack
        .reader
        .call("session_command_submit", &rename, Some(&ticket))
        .await
        .expect("submit exchange");
    assert_eq!(
        answer.structured(),
        json!({"kind": "refused"}),
        "{}",
        answer.body
    );
    stack.stop().await;
}
