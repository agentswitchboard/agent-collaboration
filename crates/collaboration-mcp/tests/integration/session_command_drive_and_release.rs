//! A read-and-write workspace ticket driving a session over the real `/mcp/session` listener,
//! and the body range read's hand-over and endings (`mac-cutover/DEL-16`, Reviewer R1 F1-F3):
//! stored body bytes leave only while the authority they were admitted under still holds, and a
//! store that cannot answer is said as unavailable, never as a missing body or a refusal.

use std::sync::Arc;

use serde_json::{Value, json};
use sqlx::Connection as _;
use workspace_capability_ticket::WorkspacePermissions;

use crate::command_requests::{
    STAGED_TEXT, append_piece, begin_stage, body_range, finalize_stage, rename, status, ticket,
    unknown_blob,
};
use crate::read_ticket_fixture::{MACHINE, OWNER, ReadTicketFixture, workspace};
use crate::session_command_rig::{CommandRig, answer};

/// Stages a queued prompt of [`STAGED_TEXT`] under request `request` as `caller`; its body is
/// kept by reference in the log's body store.
async fn stage_queued_prompt(rig: &CommandRig, caller: &[(&str, String)], request: u16) {
    let (_, _, staging) = rig
        .call(
            "session_command_stage_begin",
            &begin_stage(rig, request),
            caller,
        )
        .await;
    assert_eq!(staging["kind"], "staging", "{staging}");
    let stage_id = staging["stageId"].as_str().expect("stage id").to_owned();
    let (_, _, appended) = rig
        .call(
            "session_command_stage_append",
            &append_piece(rig, &stage_id),
            caller,
        )
        .await;
    assert_eq!(appended["receivedBytes"], STAGED_TEXT.len(), "{appended}");
    let (_, _, finalized) = rig
        .call(
            "session_command_stage_finalize",
            &finalize_stage(rig, &stage_id),
            caller,
        )
        .await;
    assert_eq!(finalized["ending"]["kind"], "queued", "{finalized}");
}

async fn store(rig: &CommandRig) -> sqlx::SqliteConnection {
    sqlx::SqliteConnection::connect(&format!("sqlite://{}", rig.log_path().display()))
        .await
        .expect("session log connection")
}

/// The one body the log's body store keeps.
async fn stored_blob_id(rig: &CommandRig) -> String {
    let mut connection = store(rig).await;
    let blob_id = sqlx::query_scalar("SELECT blob_id FROM session_body_blobs")
        .fetch_one(&mut connection)
        .await
        .expect("one stored body");
    connection.close().await.expect("close");
    blob_id
}

/// The store's tables a case takes out of reach.
#[derive(Clone, Copy)]
enum StoreTable {
    BodyBlobs,
    SessionHeaders,
}

/// Takes `table` out of the store's reach, as a store that cannot answer.
async fn break_table(rig: &CommandRig, table: StoreTable) {
    let rename = match table {
        StoreTable::BodyBlobs => "ALTER TABLE session_body_blobs RENAME TO unreachable_blobs",
        StoreTable::SessionHeaders => "ALTER TABLE session_headers RENAME TO unreachable_headers",
    };
    let mut connection = store(rig).await;
    sqlx::query(rename)
        .execute(&mut connection)
        .await
        .expect("rename table");
    connection.close().await.expect("close");
}

/// D43, R58: a ticket whose grant carries write drives its workspace's session over HTTP: a
/// rename is decided and published, and a staged prompt is queued and on record.
#[tokio::test]
async fn a_read_write_ticket_drives_a_workspace_session_over_http() {
    let rig = CommandRig::open(ReadTicketFixture::synced(2), Some(2)).await;
    let driver = [ticket(&ReadTicketFixture::ticket_granting(
        OWNER,
        2,
        WorkspacePermissions::ReadWrite,
    ))];
    let (status_code, _, renamed) = rig
        .call(
            "session_command_submit",
            &rename(&rig, 0x5401, "driven over HTTP"),
            &driver,
        )
        .await;
    assert_eq!(status_code, 200);
    assert_eq!(renamed["kind"], "answered", "{renamed}");
    assert_eq!(renamed["ending"]["kind"], "renamed", "{renamed}");
    assert_eq!(rig.central.published(), vec!["driven over HTTP".to_owned()]);
    stage_queued_prompt(&rig, &driver, 0x5402).await;
    let (_, _, queued) = rig
        .call("session_command_status", &status(&rig, 0x5402), &driver)
        .await;
    assert_eq!(queued["outcome"]["standing"], "queued", "{queued}");
}

/// R79, D43: a body range read of stored bytes is answered while the reader's ticket holds; a
/// revocation that lands between the reply's preparation and its hand-over to the HTTP body
/// sends the one refusal instead, with none of the bytes.
#[tokio::test]
async fn a_body_range_hands_stored_bytes_over_only_while_the_ticket_still_holds() {
    let rig = CommandRig::open(ReadTicketFixture::synced(2), Some(2)).await;
    let driver = [ticket(&ReadTicketFixture::ticket(OWNER, 2))];
    let reader = [ticket(&ReadTicketFixture::ticket_granting(
        OWNER,
        2,
        WorkspacePermissions::Read,
    ))];
    stage_queued_prompt(&rig, &driver, 0x5501).await;
    let range = body_range(&rig, &stored_blob_id(&rig).await);

    let (_, _, released) = rig
        .call("session_command_body_range", &range, &reader)
        .await;
    assert_eq!(released["kind"], "ok", "{released}");
    let bytes: Vec<Value> = STAGED_TEXT.bytes().map(Value::from).collect();
    assert_eq!(
        released["body"],
        json!({"kind": "range", "offset": 0, "totalBytes": STAGED_TEXT.len(), "bytes": bytes}),
    );

    let gate = Arc::clone(rig.feed.gate.gate());
    let held = gate.release_hold().hold().await;
    let request = rig.tool_request("session_command_body_range", &range, &reader);
    let mut pending = tokio::spawn(async move { answer(request.send().await).await });
    // The reply must wait at the barrier; one that comes back first bypassed it.
    tokio::select! {
        () = gate.release_hold().until_waiting(1) => {}
        bypassed = &mut pending => {
            panic!("the body range reply never reached the release barrier: {bypassed:?}")
        }
    }
    gate.advance_allowance_generation(&workspace(2).parse().expect("workspace"), 2);
    drop(held);
    let (status_code, _, revoked) = pending.await.expect("call");
    assert_eq!(status_code, 200);
    assert_eq!(
        revoked,
        json!({"kind": "ending", "ending": {"kind": "refused"}})
    );
}

/// R57, R71: a body read the store cannot answer is the session's unavailable ending, never
/// "no such body"; a session the store cannot look up is the machine-wide unavailable ending,
/// never the refusal.
#[tokio::test]
async fn a_store_that_cannot_answer_a_body_range_is_unavailable_not_missing_or_refused() {
    let rig = CommandRig::open(ReadTicketFixture::synced(2), Some(2)).await;
    let reader = [ticket(&ReadTicketFixture::ticket_granting(
        OWNER,
        2,
        WorkspacePermissions::Read,
    ))];
    let range = body_range(&rig, &unknown_blob());
    let address = serde_json::to_value(rig.session.address()).expect("address");

    break_table(&rig, StoreTable::BodyBlobs).await;
    let (_, _, body_unreadable) = rig
        .call("session_command_body_range", &range, &reader)
        .await;
    assert_eq!(
        body_unreadable,
        json!({"kind": "ending", "ending": {"kind": "authorized", "ending": {
            "kind": "unavailable", "address": address, "reason": "storeUnavailable",
        }}}),
    );

    break_table(&rig, StoreTable::SessionHeaders).await;
    let (_, _, session_unreadable) = rig
        .call("session_command_body_range", &range, &reader)
        .await;
    assert_eq!(
        session_unreadable,
        json!({"kind": "preTargetEnding", "ending": {
            "kind": "unavailable", "machineId": MACHINE, "reason": "storeUnavailable",
        }}),
    );
}
