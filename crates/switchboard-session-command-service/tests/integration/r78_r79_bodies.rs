//! R60, R78, R79: a prompt sent in pieces is "staging" with nothing in the log until finalize
//! verifies its length and hash, flushes its body, and only then writes the receipt that names
//! it; a reader who may read the session reads the body by range, anyone else is refused; and a
//! body that no longer matches its hash never reaches the agent.

use std::num::{NonZeroU32, NonZeroU64};

use sqlx::Connection as _;
use switchboard_session_calls::{
    AppendStagePieceRequest, BeginStageRequest, BodyRangeBody, BodyRangeRequest, CommandEnding,
    CommandResponse, FinalizeStageRequest, PromptSettings, ReadContractVersion,
    SessionCallResponse, StageResponse, StagedVerb,
};
use switchboard_session_command_service::sha256_hex;
use switchboard_session_payloads::{CommandReceiptState, StageId, WaitingReason};
use switchboard_session_ports::{SessionCommandPort, VerifiedReadPrincipal};

use crate::support::command_rig::{
    Rig, TestSession, count_rows, driver, person, reader, workspace,
};

const BODY: &str = "a pasted log, long enough to be sent in pieces";

async fn begin(
    rig: &Rig,
    principal: &VerifiedReadPrincipal,
    session: &TestSession,
    verb: StagedVerb,
) -> (StageId, workspace_ids::RequestId) {
    let request_id = rig.new_request_id();
    let response = rig
        .service
        .begin_stage(
            principal,
            BeginStageRequest {
                address: session.address.clone(),
                read_version: ReadContractVersion::SERVED,
                request_id: request_id.clone(),
                display_alias: Some("row-big".into()),
                sender_sequence: None,
                expires_at_ms: rig.now_ms() + 3_600_000,
                verb,
                settings: PromptSettings::unchanged(),
                attachments: Vec::new(),
                encoded_len: NonZeroU64::new(u64::try_from(BODY.len()).expect("len"))
                    .expect("positive"),
                sha256_hex: sha256_hex(BODY.as_bytes()),
                media_type: "text/plain".into(),
                name: "paste.txt".into(),
                is_text: true,
            },
        )
        .await;
    let StageResponse::Staging { stage_id, .. } = response else {
        panic!("begin answers staging, got {response:?}");
    };
    (stage_id, request_id)
}

async fn append(
    rig: &Rig,
    principal: &VerifiedReadPrincipal,
    session: &TestSession,
    stage_id: &StageId,
    offset: u64,
    piece: &str,
) -> StageResponse {
    rig.service
        .append_stage_piece(
            principal,
            AppendStagePieceRequest {
                address: session.address.clone(),
                read_version: ReadContractVersion::SERVED,
                stage_id: stage_id.clone(),
                offset,
                piece: piece.to_owned(),
            },
        )
        .await
}

async fn finalize(
    rig: &Rig,
    principal: &VerifiedReadPrincipal,
    session: &TestSession,
    stage_id: &StageId,
) -> CommandEnding {
    match rig
        .service
        .finalize_stage(
            principal,
            FinalizeStageRequest {
                address: session.address.clone(),
                read_version: ReadContractVersion::SERVED,
                stage_id: stage_id.clone(),
            },
        )
        .await
    {
        CommandResponse::Answered { ending, .. } => ending,
        other => panic!("finalize answered {other:?}"),
    }
}

#[tokio::test]
async fn a_staged_prompt_is_nothing_in_the_log_until_its_verified_body_is_flushed() {
    let rig = Rig::open().await;
    let shared = workspace(1);
    let session = rig.add_session("staged", Some(&shared)).await;
    let sender = driver(person(2), &shared);
    let (stage_id, _) = begin(&rig, &sender, &session, StagedVerb::Auto).await;
    let (head, tail) = BODY.split_at(10);
    assert!(
        matches!(
            append(&rig, &sender, &session, &stage_id, 5, head).await,
            StageResponse::Command { .. }
        ),
        "a piece at the wrong offset is refused"
    );
    let (stage_id, request_id) = begin(&rig, &sender, &session, StagedVerb::Auto).await;
    append(&rig, &sender, &session, &stage_id, 0, head).await;
    append(&rig, &sender, &session, &stage_id, 10, tail).await;
    assert_eq!(
        rig.event_rows().await,
        0,
        "staging is not received: nothing in the log"
    );
    assert_eq!(
        count_rows(&rig.path, "SELECT COUNT(*) FROM session_body_blobs").await,
        0
    );
    let ending = finalize(&rig, &sender, &session, &stage_id).await;
    assert!(
        matches!(ending, CommandEnding::Started { .. }),
        "{ending:?}"
    );
    assert_eq!(
        rig.agent.calls().iter().find_map(|call| match call {
            crate::support::made_up_agent::AgentCall::Start {
                text,
                request_id: id,
                ..
            } if *id == request_id => Some(text.clone()),
            _ => None,
        }),
        Some(BODY.to_owned()),
        "the agent gets the whole body, verified"
    );
    assert_eq!(
        count_rows(&rig.path, "SELECT COUNT(*) FROM session_body_blobs").await,
        1
    );
}

#[tokio::test]
async fn a_body_is_read_by_range_by_a_reader_and_refused_to_anyone_else() {
    let rig = Rig::open().await;
    let shared = workspace(1);
    let session = rig.add_session("ranged", Some(&shared)).await;
    let sender = driver(person(2), &shared);
    let (stage_id, _) = begin(&rig, &sender, &session, StagedVerb::Auto).await;
    append(&rig, &sender, &session, &stage_id, 0, BODY).await;
    finalize(&rig, &sender, &session, &stage_id).await;
    let blob_id: String = {
        let mut connection =
            sqlx::SqliteConnection::connect(&format!("sqlite://{}", rig.path.display()))
                .await
                .expect("connection");
        let id = sqlx::query_scalar("SELECT blob_id FROM session_body_blobs")
            .fetch_one(&mut connection)
            .await
            .expect("blob id");
        connection.close().await.expect("close");
        id
    };
    let range = |principal: VerifiedReadPrincipal| {
        let request = BodyRangeRequest {
            address: session.address.clone(),
            read_version: ReadContractVersion::SERVED,
            blob_id: blob_id.parse().expect("blob id"),
            offset: 2,
            max_bytes: NonZeroU32::new(6).expect("positive"),
        };
        let service = rig.service.clone();
        async move { service.read_body_range(&principal, request).await }
    };
    let read = range(reader(person(3), &shared)).await;
    let SessionCallResponse::Ok { body, .. } = read else {
        panic!("{read:?}");
    };
    assert_eq!(
        body,
        BodyRangeBody::Range {
            offset: 2,
            total_bytes: u64::try_from(BODY.len()).expect("len"),
            bytes: BODY.as_bytes()[2..8].to_vec(),
        }
    );
    let refused = range(reader(person(4), &workspace(9))).await;
    assert!(
        matches!(refused, SessionCallResponse::Ending { .. }),
        "no hint that the session exists: {refused:?}"
    );
}

#[tokio::test]
async fn a_body_changed_after_its_receipt_never_reaches_the_agent() {
    let rig = Rig::open().await;
    let shared = workspace(1);
    let session = rig.add_session("tampered", Some(&shared)).await;
    let sender = driver(person(2), &shared);
    // A turn runs, so the staged prompt waits in the queue.
    rig.agent.begin_turn("turn-running".parse().expect("turn"));
    let (stage_id, request_id) = begin(&rig, &sender, &session, StagedVerb::Queue).await;
    append(&rig, &sender, &session, &stage_id, 0, BODY).await;
    let ending = finalize(&rig, &sender, &session, &stage_id).await;
    assert!(matches!(ending, CommandEnding::Queued { .. }), "{ending:?}");
    let mut connection =
        sqlx::SqliteConnection::connect(&format!("sqlite://{}", rig.path.display()))
            .await
            .expect("connection");
    sqlx::query("UPDATE session_body_blobs SET body = CAST('tampered' AS BLOB)")
        .execute(&mut connection)
        .await
        .expect("tamper");
    connection.close().await.expect("close");
    rig.end_turn(&session).await;
    assert_eq!(
        rig.agent.prompt_calls_for(&request_id),
        0,
        "a body that fails its hash is never handed on (R79)"
    );
    let receipt = rig
        .writer
        .receipt(&session.key, request_id.as_str())
        .await
        .expect("receipt")
        .expect("on record");
    assert_eq!(receipt.state, CommandReceiptState::Paused);
    assert_eq!(receipt.refusal, None);
    let waiting = rig.waiting(&session).await;
    assert_eq!(waiting, rig.rebuilt(&session).await);
    assert!(matches!(waiting.as_slice(), [entry]
        if entry.request_id == request_id && entry.hold_reason == Some(WaitingReason::TextDamaged)));
}
