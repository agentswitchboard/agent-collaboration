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
        side_lease_id: None,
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

#[tokio::test]
async fn a_read_only_ticket_is_refused_commands_and_reads_a_body_range_through_the_host() {
    use switchboard_session_calls::{BeginStageRequest, PromptSettings, StagedVerb};

    let mut stack = V10Stack::start().await;
    let ticket = ticket_credential(&stack.owner_read_only_ticket().await);
    let inspected = answered_json(stack.inspect_when_ready(&ticket).await);
    assert_eq!(inspected["kind"], "ok", "{inspected}");
    let call = async |tool: &str, arguments: serde_json::Value| {
        answered_json(
            stack
                .reader
                .call(tool, &arguments, Some(&ticket))
                .await
                .expect("HTTP exchange"),
        )
    };
    let page = call("session_read_page", super::page_request(&stack)).await;
    assert_eq!(page["kind"], "ok");
    assert_eq!(page["body"]["items"], json!([super::seeded_item()]));
    let range = call(
        "session_command_body_range",
        json!(BodyRangeRequest {
            address: stack.address(),
            read_version: ReadContractVersion::SERVED,
            blob_id: "019f0000-0000-7000-8000-00000000b10b"
                .parse()
                .expect("blob"),
            offset: 0,
            max_bytes: 1024.try_into().expect("bytes"),
        }),
    )
    .await;
    assert_eq!(range["kind"], "ok");
    assert_eq!(range["body"], json!({"kind":"notFound"}));
    let initial_head = page["body"]["asOf"]
        .as_str()
        .expect("pin")
        .parse::<u64>()
        .expect("event number");
    let rename_body = |id: &str| {
        json!(CommandRequest {
            side_lease_id: None,
            address: stack.address(),
            read_version: ReadContractVersion::SERVED,
            request_id: id.parse().expect("request"),
            display_alias: None,
            sender_sequence: None,
            expires_at_ms: u64::MAX,
            action: CommandAction::RenameSession {
                title: NEW_TITLE.to_owned()
            },
        })
    };
    let rename = call("session_command_submit", rename_body(RENAME_REQUEST)).await;
    assert_eq!(rename, json!({"kind":"refused"}));
    let stage = call(
        "session_command_stage_begin",
        json!(BeginStageRequest {
            address: stack.address(),
            read_version: ReadContractVersion::SERVED,
            request_id: "019f0000-0000-7000-8000-00000000c0df"
                .parse()
                .expect("request"),
            display_alias: None,
            sender_sequence: None,
            expires_at_ms: u64::MAX,
            verb: StagedVerb::Queue,
            settings: PromptSettings::unchanged(),
            attachments: Vec::new(),
            encoded_len: 1.try_into().expect("length"),
            sha256_hex: "0".repeat(64).parse().expect("digest"),
            media_type: "text/plain".into(),
            name: "prompt.txt".into(),
            is_text: true,
        }),
    )
    .await;
    assert_eq!(
        stage,
        json!({"kind":"command","response":{"kind":"refused"}})
    );

    let drive = ticket_credential(&stack.owner_ticket().await);
    let status = answered_json(
        stack
            .reader
            .call(
                "session_command_status",
                &json!(RequestStatusRequest {
                    address: stack.address(),
                    read_version: ReadContractVersion::SERVED,
                    request_id: RENAME_REQUEST.parse().expect("request"),
                }),
                Some(&drive),
            )
            .await
            .expect("status exchange"),
    );
    assert_eq!(status["kind"], "answered", "{status}");
    assert_eq!(status["outcome"]["kind"], "notAdmitted", "{status}");
    assert_eq!(status["outcome"]["confirmedThrough"], initial_head);
    assert_eq!(status["outcome"]["requestId"], RENAME_REQUEST);
    // Asking status retires an unrecorded id. Compare identical requests under both
    // permissions on a second id that no status query has retired.
    let before_control = call("session_read_page", super::page_request(&stack)).await;
    assert_eq!(before_control["kind"], "ok");
    let control = rename_body("019f0000-0000-7000-8000-00000000c0e0");
    assert_eq!(
        call("session_command_submit", control.clone()).await,
        json!({"kind":"refused"})
    );
    let after_refusal = call("session_read_page", super::page_request(&stack)).await;
    assert_eq!(
        after_refusal["body"]["asOf"],
        before_control["body"]["asOf"]
    );
    let accepted = answered_json(
        stack
            .reader
            .call("session_command_submit", &control, Some(&drive))
            .await
            .expect("drive control"),
    );
    assert_eq!(accepted["ending"]["kind"], "renamed", "{accepted}");
    assert_eq!(accepted["ending"]["title"], NEW_TITLE);
    let confirmed = answered_json(
        stack
            .reader
            .call(
                "session_command_status",
                &json!(RequestStatusRequest {
                    address: stack.address(),
                    read_version: ReadContractVersion::SERVED,
                    request_id: "019f0000-0000-7000-8000-00000000c0e0"
                        .parse()
                        .expect("request"),
                }),
                Some(&drive),
            )
            .await
            .expect("control status"),
    );
    assert_eq!(confirmed["outcome"]["kind"], "onRecord");
    stack.stop().await;
}
