//! R60, R69, M19: a stage is admitted as a prompt is. Its manifest's whole length is reserved
//! against its sender's, its session's and every session's bounds before "staging" is answered,
//! and every way a stage ends gives that room back, expiry included through the sweep on the
//! injected clock. An open stage binds its request id to its sender and manifest. Finalize
//! checks the stage's own sender sequence under the owner before the stage is consumed, and a
//! sender order the log cannot read admits nothing.

use std::num::NonZeroU64;
use std::time::Duration;

use router_clock::RuntimeClock as _;
use sqlx::Connection as _;
use switchboard_session_calls::{
    AppendStagePieceRequest, BeginStageRequest, CancelStageRequest, CommandEnding, CommandResponse,
    FinalizeStageRequest, PromptSettings, ReadContractVersion, RequestStatusOutcome, StageResponse,
    StagedVerb,
};
use switchboard_session_command_service::{CommandLimits, sha256_hex};
use switchboard_session_payloads::{CommandRefusalCode, StageId};
use switchboard_session_ports::{SessionCommandPort, VerifiedReadPrincipal};
use tokio_util::sync::CancellationToken;
use workspace_ids::RequestId;

use crate::support::command_rig::{Rig, TestSession, auto, driver, person, workspace};

fn body(mark: char, bytes: usize) -> String {
    std::iter::repeat_n(mark, bytes).collect()
}

fn manifest(
    rig: &Rig,
    session: &TestSession,
    request_id: &RequestId,
    text: &str,
    sender_sequence: Option<u64>,
) -> BeginStageRequest {
    BeginStageRequest {
        address: session.address.clone(),
        read_version: ReadContractVersion::SERVED,
        request_id: request_id.clone(),
        display_alias: Some("row-staged".into()),
        sender_sequence: sender_sequence.and_then(NonZeroU64::new),
        expires_at_ms: rig.now_ms() + 3_600_000,
        verb: StagedVerb::Auto,
        settings: PromptSettings::unchanged(),
        attachments: Vec::new(),
        encoded_len: NonZeroU64::new(u64::try_from(text.len()).expect("len")).expect("positive"),
        sha256_hex: sha256_hex(text.as_bytes()),
        media_type: "text/plain".into(),
        name: "paste.txt".into(),
        is_text: true,
    }
}

async fn begin(
    rig: &Rig,
    principal: &VerifiedReadPrincipal,
    request: BeginStageRequest,
) -> StageResponse {
    rig.service.begin_stage(principal, request).await
}

/// The stage a begin opened; anything else fails the test.
fn staged(response: &StageResponse) -> (StageId, u64, u64) {
    match response {
        StageResponse::Staging {
            stage_id,
            expires_at_ms,
            received_bytes,
            ..
        } => (stage_id.clone(), *expires_at_ms, *received_bytes),
        other => panic!("expected staging, got {other:?}"),
    }
}

/// The unrecorded refusal a stage call answered; anything else fails the test.
fn refused(response: &StageResponse) -> CommandRefusalCode {
    match response {
        StageResponse::Command {
            response:
                CommandResponse::Answered {
                    ending:
                        CommandEnding::Refused {
                            reason,
                            event_number: None,
                            ..
                        },
                    ..
                },
        } => *reason,
        other => panic!("expected an unrecorded refusal, got {other:?}"),
    }
}

async fn append(
    rig: &Rig,
    principal: &VerifiedReadPrincipal,
    session: &TestSession,
    stage_id: &StageId,
    offset: u64,
    piece: &str,
) {
    let response = rig
        .service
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
        .await;
    assert!(
        matches!(response, StageResponse::Staging { .. }),
        "{response:?}"
    );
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

async fn cancel(
    rig: &Rig,
    principal: &VerifiedReadPrincipal,
    session: &TestSession,
    stage_id: &StageId,
) {
    let response = rig
        .service
        .cancel_stage(
            principal,
            CancelStageRequest {
                address: session.address.clone(),
                read_version: ReadContractVersion::SERVED,
                stage_id: stage_id.clone(),
            },
        )
        .await;
    assert!(
        matches!(response, StageResponse::Cancelled { .. }),
        "{response:?}"
    );
}

async fn last_sequence(rig: &Rig, session: &TestSession, sender: u8) -> u64 {
    rig.writer
        .sender_last_sequence(&session.key, person(sender).as_str())
        .await
        .expect("sender order")
}

#[tokio::test]
async fn a_staged_prompt_out_of_order_is_refused_at_finalize_and_kept_until_the_missing_one() {
    let rig = Rig::open().await;
    let shared = workspace(1);
    let session = rig.add_session("staged-order", Some(&shared)).await;
    let sender = driver(person(2), &shared);
    let text = body('s', 40);
    let request_id = rig.new_request_id();
    let (stage_id, _, _) = staged(
        &begin(
            &rig,
            &sender,
            manifest(&rig, &session, &request_id, &text, Some(2)),
        )
        .await,
    );
    append(&rig, &sender, &session, &stage_id, 0, &text).await;

    let early = finalize(&rig, &sender, &session, &stage_id).await;

    assert!(
        matches!(
            early,
            CommandEnding::Refused {
                reason: CommandRefusalCode::OutOfOrder,
                event_number: None,
                expected_sequence: Some(1),
                ..
            }
        ),
        "{early:?}"
    );
    assert_eq!(
        last_sequence(&rig, &session, 2).await,
        0,
        "order not advanced"
    );
    assert_eq!(rig.agent.prompt_calls_for(&request_id), 0);
    // The missing prompt arrives, its turn ends, and the kept stage is finalized again.
    let mut first = rig.command(&session, &rig.new_request_id(), auto("first"));
    first.sender_sequence = NonZeroU64::new(1);
    let ending = rig.ending(&sender, first).await;
    assert!(
        matches!(ending, CommandEnding::Started { .. }),
        "{ending:?}"
    );
    rig.end_turn(&session).await;

    let late = finalize(&rig, &sender, &session, &stage_id).await;

    assert!(matches!(late, CommandEnding::Started { .. }), "{late:?}");
    assert_eq!(last_sequence(&rig, &session, 2).await, 2);
    assert_eq!(rig.agent.prompt_calls_for(&request_id), 1);
}

#[tokio::test]
async fn a_senders_open_stages_are_bounded_together_and_a_cancel_returns_the_room() {
    let rig = Rig::open_with(CommandLimits {
        max_stage_bytes_per_sender: 100,
        ..CommandLimits::default()
    })
    .await;
    let shared = workspace(1);
    let one = rig.add_session("sender-one", Some(&shared)).await;
    let two = rig.add_session("sender-two", Some(&shared)).await;
    let (alice, bob) = (driver(person(2), &shared), driver(person(3), &shared));
    let text = body('a', 60);
    let first = rig.new_request_id();
    let (stage_id, _, _) =
        staged(&begin(&rig, &alice, manifest(&rig, &one, &first, &text, None)).await);

    let over = begin(
        &rig,
        &alice,
        manifest(&rig, &two, &rig.new_request_id(), &text, None),
    )
    .await;

    assert_eq!(refused(&over), CommandRefusalCode::QueueFull);
    staged(
        &begin(
            &rig,
            &bob,
            manifest(&rig, &two, &rig.new_request_id(), &text, None),
        )
        .await,
    );
    cancel(&rig, &alice, &one, &stage_id).await;
    staged(
        &begin(
            &rig,
            &alice,
            manifest(&rig, &two, &rig.new_request_id(), &text, None),
        )
        .await,
    );
    assert_eq!(rig.event_rows().await, 0, "a refused begin records nothing");
}

#[tokio::test]
async fn a_sessions_open_stages_are_bounded_together_and_a_finalize_returns_the_room() {
    let rig = Rig::open_with(CommandLimits {
        max_stage_bytes_per_sender: 100,
        max_stage_bytes_per_session: 100,
        ..CommandLimits::default()
    })
    .await;
    let shared = workspace(1);
    let one = rig.add_session("session-one", Some(&shared)).await;
    let two = rig.add_session("session-two", Some(&shared)).await;
    let three = rig.add_session("session-three", Some(&shared)).await;
    let (alice, bob) = (driver(person(2), &shared), driver(person(3), &shared));
    let text = body('b', 60);
    let (stage_id, _, _) = staged(
        &begin(
            &rig,
            &alice,
            manifest(&rig, &one, &rig.new_request_id(), &text, None),
        )
        .await,
    );

    let over = begin(
        &rig,
        &bob,
        manifest(&rig, &one, &rig.new_request_id(), &text, None),
    )
    .await;

    assert_eq!(refused(&over), CommandRefusalCode::QueueFull);
    staged(
        &begin(
            &rig,
            &bob,
            manifest(&rig, &two, &rig.new_request_id(), &text, None),
        )
        .await,
    );
    append(&rig, &alice, &one, &stage_id, 0, &text).await;
    let ending = finalize(&rig, &alice, &one, &stage_id).await;
    assert!(
        matches!(ending, CommandEnding::Started { .. }),
        "{ending:?}"
    );
    // Seen from another session, so only the finalize itself can have given Alice's room back.
    staged(
        &begin(
            &rig,
            &alice,
            manifest(&rig, &three, &rig.new_request_id(), &text, None),
        )
        .await,
    );
    staged(
        &begin(
            &rig,
            &driver(person(4), &shared),
            manifest(&rig, &one, &rig.new_request_id(), &text, None),
        )
        .await,
    );
}

#[tokio::test]
async fn every_open_stage_is_bounded_together_and_a_single_stage_by_its_own_bound() {
    let rig = Rig::open_with(CommandLimits {
        max_stage_bytes: 80,
        max_stage_bytes_global: 100,
        ..CommandLimits::default()
    })
    .await;
    let shared = workspace(1);
    let one = rig.add_session("global-one", Some(&shared)).await;
    let two = rig.add_session("global-two", Some(&shared)).await;
    let (alice, bob) = (driver(person(2), &shared), driver(person(3), &shared));
    let text = body('c', 60);
    let (stage_id, _, _) = staged(
        &begin(
            &rig,
            &alice,
            manifest(&rig, &one, &rig.new_request_id(), &text, None),
        )
        .await,
    );

    let over = begin(
        &rig,
        &bob,
        manifest(&rig, &two, &rig.new_request_id(), &text, None),
    )
    .await;
    let too_large = begin(
        &rig,
        &bob,
        manifest(&rig, &two, &rig.new_request_id(), &body('d', 81), None),
    )
    .await;

    assert_eq!(refused(&over), CommandRefusalCode::QueueFull);
    assert_eq!(refused(&too_large), CommandRefusalCode::PromptTooLarge);
    cancel(&rig, &alice, &one, &stage_id).await;
    staged(
        &begin(
            &rig,
            &bob,
            manifest(&rig, &two, &rig.new_request_id(), &text, None),
        )
        .await,
    );
}

#[tokio::test]
async fn an_abandoned_stage_gives_back_its_room_and_its_body_once_the_clock_passes_its_life() {
    let lifetime = Duration::from_secs(60);
    let sweep_every = Duration::from_secs(30);
    let rig = Rig::open_with(CommandLimits {
        max_stage_bytes_global: 100,
        stage_lifetime: lifetime,
        stage_sweep_interval: sweep_every,
        ..CommandLimits::default()
    })
    .await;
    let shared = workspace(1);
    let one = rig.add_session("abandoned-one", Some(&shared)).await;
    let two = rig.add_session("abandoned-two", Some(&shared)).await;
    let (alice, bob) = (driver(person(2), &shared), driver(person(3), &shared));
    let text = body('e', 60);
    let abandoned = rig.new_request_id();
    let (stage_id, _, _) =
        staged(&begin(&rig, &alice, manifest(&rig, &one, &abandoned, &text, None)).await);
    append(&rig, &alice, &one, &stage_id, 0, &body('e', 30)).await;
    let stop = CancellationToken::new();
    let parked_at = rig.clock.monotonic_now();
    let sweeper = tokio::spawn(rig.service.clone().run_stage_sweeper(stop.clone()));
    rig.clock
        .not_due_check_now(parked_at.after(sweep_every))
        .await;

    rig.clock
        .advance(lifetime + Duration::from_secs(1))
        .expect("advance");
    let woke_at = rig.clock.monotonic_now();
    rig.clock
        .not_due_check_now(woke_at.after(sweep_every))
        .await;

    staged(
        &begin(
            &rig,
            &bob,
            manifest(&rig, &two, &rig.new_request_id(), &text, None),
        )
        .await,
    );
    let outcome = rig.outcome(&alice, &one, &abandoned).await;
    assert!(
        matches!(
            outcome,
            RequestStatusOutcome::NotAdmitted { stage_id: None, .. }
        ),
        "the sweep dropped the abandoned stage and its body: {outcome:?}"
    );
    stop.cancel();
    sweeper.await.expect("the sweeper stops");
}

#[tokio::test]
async fn a_second_begin_under_an_open_request_id_with_another_manifest_is_a_conflict() {
    let rig = Rig::open().await;
    let shared = workspace(1);
    let session = rig.add_session("conflict-manifest", Some(&shared)).await;
    let sender = driver(person(2), &shared);
    let (first_text, other_text) = (body('f', 30), body('g', 31));
    let request_id = rig.new_request_id();
    let (stage_id, _, _) = staged(
        &begin(
            &rig,
            &sender,
            manifest(&rig, &session, &request_id, &first_text, None),
        )
        .await,
    );

    let other = begin(
        &rig,
        &sender,
        manifest(&rig, &session, &request_id, &other_text, None),
    )
    .await;

    assert_eq!(refused(&other), CommandRefusalCode::RequestIdConflict);
    assert_eq!(rig.event_rows().await, 0, "no receipt before finalize");
    append(&rig, &sender, &session, &stage_id, 0, &first_text).await;
    let ending = finalize(&rig, &sender, &session, &stage_id).await;
    assert!(
        matches!(ending, CommandEnding::Started { .. }),
        "{ending:?}"
    );
}

#[tokio::test]
async fn a_second_begin_under_an_open_request_id_by_another_sender_is_a_conflict() {
    let rig = Rig::open().await;
    let shared = workspace(1);
    let session = rig.add_session("conflict-sender", Some(&shared)).await;
    let (alice, bob) = (driver(person(2), &shared), driver(person(3), &shared));
    let text = body('h', 30);
    let request_id = rig.new_request_id();
    staged(
        &begin(
            &rig,
            &alice,
            manifest(&rig, &session, &request_id, &text, None),
        )
        .await,
    );

    let other = begin(
        &rig,
        &bob,
        manifest(&rig, &session, &request_id, &text, None),
    )
    .await;

    assert_eq!(refused(&other), CommandRefusalCode::RequestIdConflict);
    assert_eq!(rig.event_rows().await, 0, "no receipt before finalize");
}

#[tokio::test]
async fn the_same_begin_again_recovers_its_open_stage_without_reserving_twice() {
    let rig = Rig::open_with(CommandLimits {
        max_stage_bytes_global: 60,
        ..CommandLimits::default()
    })
    .await;
    let shared = workspace(1);
    let session = rig.add_session("recovered", Some(&shared)).await;
    let sender = driver(person(2), &shared);
    let text = body('i', 60);
    let request_id = rig.new_request_id();
    let (stage_id, expires_at_ms, _) = staged(
        &begin(
            &rig,
            &sender,
            manifest(&rig, &session, &request_id, &text, None),
        )
        .await,
    );
    append(&rig, &sender, &session, &stage_id, 0, &body('i', 10)).await;

    let again = begin(
        &rig,
        &sender,
        manifest(&rig, &session, &request_id, &text, None),
    )
    .await;

    assert_eq!(staged(&again), (stage_id.clone(), expires_at_ms, 10));
    assert_eq!(rig.event_rows().await, 0, "no receipt before finalize");
    let other = begin(
        &rig,
        &sender,
        manifest(&rig, &session, &rig.new_request_id(), &text, None),
    )
    .await;
    assert_eq!(
        refused(&other),
        CommandRefusalCode::QueueFull,
        "one reservation is held"
    );
    cancel(&rig, &sender, &session, &stage_id).await;
    staged(
        &begin(
            &rig,
            &sender,
            manifest(&rig, &session, &rig.new_request_id(), &text, None),
        )
        .await,
    );
}

#[tokio::test]
async fn a_sender_order_the_log_cannot_read_admits_no_prompt() {
    let rig = Rig::open().await;
    let shared = workspace(1);
    let session = rig.add_session("damaged-order", Some(&shared)).await;
    let sender = driver(person(2), &shared);
    let mut connection =
        sqlx::SqliteConnection::connect(&format!("sqlite://{}", rig.path.display()))
            .await
            .expect("connection");
    let session_log_id: String =
        sqlx::query_scalar("SELECT session_log_id FROM session_headers WHERE session_key = ?")
            .bind(session.key.as_str())
            .fetch_one(&mut connection)
            .await
            .expect("session log id");
    sqlx::query(
        "INSERT INTO session_sender_order (sender_order_row_id, session_log_id, sender_person_id, \
         last_sequence, created_at, updated_at) VALUES (?, ?, ?, -5, 0, 0)",
    )
    .bind(rig.writer.mint_event_id().as_str())
    .bind(&session_log_id)
    .bind(person(2).as_str())
    .execute(&mut connection)
    .await
    .expect("damaged order row");
    connection.close().await.expect("close");
    let request_id = rig.new_request_id();
    let mut request = rig.command(&session, &request_id, auto("in order?"));
    request.sender_sequence = NonZeroU64::new(1);

    let ending = rig.ending(&sender, request).await;

    assert!(
        matches!(
            ending,
            CommandEnding::Refused {
                reason: CommandRefusalCode::RecordingBehind,
                event_number: None,
                ..
            }
        ),
        "{ending:?}"
    );
    assert_eq!(rig.agent.prompt_calls_for(&request_id), 0);
}

#[tokio::test]
async fn text_only_stages_must_fit_the_escaped_frame_before_a_body_or_receipt_is_saved() {
    use crate::support::command_rig::{count_rows, turn};
    use switchboard_session_payloads::session_client::MAX_ACP_FRAME_BYTES;

    // Measure the reserved steering envelope independently, including the line delimiter.
    let name = "text-frame";
    let envelope = serde_json::json!({
        "jsonrpc":"2.0", "id":"019f0000-0000-7000-8000-000000000001",
        "method":"_session/steering",
        "params":{"sessionId":name,"prompt":[{"type":"text","text":""}],
            "_meta":{"steering":{"idleBehavior":"promptRequired"}}}
    });
    let overhead = serde_json::to_vec(&envelope).expect("envelope").len() + 1;
    let room = MAX_ACP_FRAME_BYTES - overhead;
    for (mark, length, fits) in [
        ('x', room, true),
        ('x', room + 1, false),
        ('\u{1}', room / 6 + 1, false),
    ] {
        let rig = Rig::open().await;
        let shared = workspace(1);
        let session = rig.add_session(name, Some(&shared)).await;
        let sender = driver(person(1), &shared);
        let id = rig.new_request_id();
        let text = mark.to_string().repeat(length);
        let mut request = manifest(&rig, &session, &id, &text, None);
        if !fits {
            rig.agent.begin_turn(turn("busy"));
            request.verb = StagedVerb::Queue;
        }
        let (stage_id, _, _) = staged(&begin(&rig, &sender, request).await);
        let mut offset = 0;
        for chunk in text
            .as_bytes()
            .chunks(switchboard_session_calls::STAGE_PIECE_MAX_BYTES)
        {
            append(
                &rig,
                &sender,
                &session,
                &stage_id,
                offset,
                std::str::from_utf8(chunk).expect("ASCII"),
            )
            .await;
            offset += u64::try_from(chunk.len()).expect("piece length");
        }
        drop(text);
        let answer = finalize(&rig, &sender, &session, &stage_id).await;
        if fits {
            assert!(
                matches!(answer, CommandEnding::Started { .. }),
                "{answer:?}"
            );
            assert_eq!(rig.agent.prompt_calls_for(&id), 1);
        } else {
            assert!(
                matches!(
                    answer,
                    CommandEnding::Refused {
                        reason: CommandRefusalCode::PromptTooLarge,
                        event_number: None,
                        ..
                    }
                ),
                "{answer:?}"
            );
            assert_eq!(rig.agent.prompt_calls_for(&id), 0);
            assert_eq!(rig.event_rows().await, 0);
            assert_eq!(
                count_rows(&rig.path, "SELECT count(*) FROM session_body_blobs").await,
                0
            );
        }
        assert!(rig.waiting(&session).await.is_empty());
        rig.close().await;
    }
}
