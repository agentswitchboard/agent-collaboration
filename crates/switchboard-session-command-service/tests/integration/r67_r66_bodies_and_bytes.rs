//! R67, R78, R60: a staged prompt pulled back from the queue returns whole, as its body
//! reference, and its body stays readable by range, for a repeat of the pull-back before and
//! after a restart; a deleted staged prompt's body is still released. R66, A20: a waiting
//! prompt kept by reference counts its whole body against the per-session waiting cap, and
//! every session's waiting prompts together stay under the global waiting cap.

#[path = "queue_durability.rs"]
mod durability;
pub(crate) use durability::interleavings::{FaultKind, QueueFault};

use std::num::{NonZeroU32, NonZeroU64};

use switchboard_session_calls::{
    AppendStagePieceRequest, BeginStageRequest, BodyRangeBody, BodyRangeRequest, CommandAction,
    CommandEnding, CommandResponse, FinalizeStageRequest, PromptSettings, PulledBackPart,
    QueueChange, ReadContractVersion, SessionCallResponse, StageResponse, StagedVerb,
};
use switchboard_session_command_service::{CommandLimits, sha256_hex};
use switchboard_session_log::{AdmittedPart, BodyBlobRead, SessionLogEventPayload};
use switchboard_session_payloads::{
    BodyBlobId, BoundedText, CommandRefusalCode, ItemBody, UserBody,
};
use switchboard_session_ports::{SessionCommandPort, VerifiedReadPrincipal};
use workspace_ids::RequestId;

use crate::support::command_rig::{
    Rig, TestSession, drive_only, driver, person, version, workspace,
};

/// A body larger than the 256-byte preview its user message shows (R78): 2 KiB of letters
/// whose position shows in the text, so a cut or a shifted range reads differently.
pub(crate) fn two_kib_body(seed: u8) -> String {
    (0..2048_u32)
        .map(|at| char::from(b'a' + u8::try_from((at + u32::from(seed)) % 26).expect("letter")))
        .collect()
}

/// Queue a text body in one piece and finalize it under a new request id.
pub(crate) async fn stage(
    rig: &Rig,
    principal: &VerifiedReadPrincipal,
    session: &TestSession,
    body: &str,
) -> (RequestId, CommandEnding) {
    let deadline = rig.now_ms() + 3_600_000;
    stage_body(rig, principal, session, body, deadline, true).await
}

/// [`stage`] for a request that must arrive by `expires_at_ms`, as text or as a file.
async fn stage_body(
    rig: &Rig,
    principal: &VerifiedReadPrincipal,
    session: &TestSession,
    body: &str,
    expires_at_ms: u64,
    is_text: bool,
) -> (RequestId, CommandEnding) {
    let request_id = rig.new_request_id();
    let begun = rig
        .service
        .begin_stage(
            principal,
            BeginStageRequest {
                address: session.address.clone(),
                read_version: ReadContractVersion::SERVED,
                request_id: request_id.clone(),
                display_alias: Some("row-staged".into()),
                sender_sequence: None,
                expires_at_ms,
                verb: StagedVerb::Queue,
                settings: PromptSettings::unchanged(),
                attachments: Vec::new(),
                encoded_len: NonZeroU64::new(u64::try_from(body.len()).expect("len"))
                    .expect("positive"),
                sha256_hex: sha256_hex(body.as_bytes()),
                media_type: if is_text {
                    "text/plain"
                } else {
                    "application/pdf"
                }
                .into(),
                name: if is_text { "paste.txt" } else { "report.pdf" }.into(),
                is_text,
            },
        )
        .await;
    let StageResponse::Staging { stage_id, .. } = begun else {
        panic!("begin answers staging, got {begun:?}");
    };
    let appended = rig
        .service
        .append_stage_piece(
            principal,
            AppendStagePieceRequest {
                address: session.address.clone(),
                read_version: ReadContractVersion::SERVED,
                stage_id: stage_id.clone(),
                offset: 0,
                piece: body.to_owned(),
            },
        )
        .await;
    assert!(
        matches!(appended, StageResponse::Staging { .. }),
        "{appended:?}"
    );
    let finalized = rig
        .service
        .finalize_stage(
            principal,
            FinalizeStageRequest {
                address: session.address.clone(),
                read_version: ReadContractVersion::SERVED,
                stage_id,
            },
        )
        .await;
    let CommandResponse::Answered { ending, .. } = finalized else {
        panic!("finalize answered {finalized:?}");
    };
    (request_id, ending)
}

/// The whole body `blob_id` names, read by range through the command port (R78).
async fn read_whole_body(
    rig: &Rig,
    principal: &VerifiedReadPrincipal,
    session: &TestSession,
    blob_id: &BodyBlobId,
) -> BodyRangeBody {
    let read = rig
        .service
        .read_body_range(
            principal,
            BodyRangeRequest {
                address: session.address.clone(),
                read_version: ReadContractVersion::SERVED,
                blob_id: blob_id.clone(),
                offset: 0,
                max_bytes: NonZeroU32::new(4096).expect("positive"),
            },
        )
        .await;
    let SessionCallResponse::Ok { body, .. } = read else {
        panic!("the range read answered {read:?}");
    };
    body
}

/// The body reference the session's only waiting entry was admitted with.
async fn waiting_body(rig: &Rig, session: &TestSession) -> BodyBlobId {
    let waiting = rig.waiting(session).await;
    let [entry] = waiting.as_slice() else {
        panic!("one entry waits: {waiting:?}");
    };
    match entry.prompt.parts.as_slice() {
        [AdmittedPart::ByReference { body_ref, .. }] => body_ref.blob_id.clone(),
        other => panic!("a staged prompt waits by reference: {other:?}"),
    }
}

fn entry_change(target: &RequestId, delete: bool) -> CommandAction {
    if delete {
        CommandAction::DeleteQueued {
            target_request_id: target.clone(),
            expected_version: version(1),
        }
    } else {
        CommandAction::PullBackQueued {
            target_request_id: target.clone(),
            expected_version: version(1),
        }
    }
}

fn refused_queue_full(ending: &CommandEnding) -> bool {
    matches!(
        ending,
        CommandEnding::Refused {
            reason: CommandRefusalCode::QueueFull,
            ..
        }
    )
}

#[tokio::test]
async fn historical_expiry_still_removes_the_entry_on_replay() {
    use crate::support::command_rig::{queue, turn};
    use switchboard_session_log::{CommandEvent, SessionLogEventPayload};
    use switchboard_session_payloads::CommandReceiptState;
    let rig = Rig::open().await;
    let shared = workspace(1);
    let session = rig.add_session("historical", Some(&shared)).await;
    let id = rig.new_request_id();
    rig.agent.begin_turn(turn("busy"));
    let queued = rig
        .ending(
            &driver(person(1), &shared),
            rig.command(&session, &id, queue("old")),
        )
        .await;
    assert!(matches!(queued, CommandEnding::Queued { .. }));
    let command: CommandEvent = serde_json::from_value(serde_json::json!({
        "kind": "entryChanged", "targetRequestId": id, "change": "expired"
    }))
    .expect("historical expiry");
    let event = rig
        .writer
        .new_command_event(id.as_str(), SessionLogEventPayload::Command { command });
    rig.writer
        .commit_events(session.key.clone(), None, vec![event])
        .await
        .expect("historical log");
    let rig = rig.restart().await;
    assert!(rig.waiting(&session).await.is_empty());
    assert!(rig.rebuilt(&session).await.is_empty());
    let receipt = rig
        .writer
        .receipt(&session.key, id.as_str())
        .await
        .expect("read")
        .expect("receipt");
    assert_eq!(receipt.state, CommandReceiptState::Expired);
}

#[tokio::test]
async fn arrival_deadline_does_not_expire_accepted_inline_or_staged_prompts() {
    use crate::support::command_rig::{queue, turn};
    for staged in [false, true] {
        let rig = Rig::open().await;
        let shared = workspace(1);
        let session = rig.add_session("late-turn", Some(&shared)).await;
        let sender = driver(person(2), &shared);
        rig.agent.begin_turn(turn("busy"));
        let body = two_kib_body(3);
        let deadline = rig.now_ms() + 60_000;
        let (id, answer) = if staged {
            stage_body(&rig, &sender, &session, &body, deadline, true).await
        } else {
            let id = rig.new_request_id();
            let mut request = rig.command(&session, &id, queue(&body));
            request.expires_at_ms = deadline;
            (id, rig.ending(&sender, request).await)
        };
        assert!(matches!(answer, CommandEnding::Queued { .. }), "{answer:?}");
        if staged {
            waiting_body(&rig, &session).await;
        }
        rig.clock
            .advance(std::time::Duration::from_secs(600))
            .expect("advance");
        let mut late = rig.command(&session, &rig.new_request_id(), queue("too late"));
        late.expires_at_ms = deadline;
        assert!(matches!(
            rig.ending(&sender, late).await,
            CommandEnding::Refused {
                reason: CommandRefusalCode::RequestExpired,
                ..
            }
        ));
        assert_eq!(rig.agent.prompt_calls_for(&id), 0);
        rig.end_turn(&session).await;
        assert_eq!(rig.agent.prompt_calls_for(&id), 1, "staged={staged}");
        assert_eq!(rig.agent.prompt_for(&id).expect("delivered").text, body);
        rig.end_turn(&session).await;
        assert_eq!(rig.agent.prompt_calls_for(&id), 1);
        assert!(rig.waiting(&session).await.is_empty());
    }
}

#[tokio::test]
async fn a_pulled_back_staged_prompt_returns_its_body_whole_and_a_repeat_after_restart_still_reads_it()
 {
    // Arrange: a turn runs, so a staged 2 KiB prompt waits in the queue.
    let rig = Rig::open().await;
    let shared = workspace(1);
    let session = rig.add_session("pulled", Some(&shared)).await;
    let sender = driver(person(2), &shared);
    rig.agent.begin_turn("turn-running".parse().expect("turn"));
    let body = two_kib_body(0);
    let (target, queued) = stage(&rig, &sender, &session, &body).await;
    assert!(matches!(queued, CommandEnding::Queued { .. }), "{queued:?}");
    let blob_id = waiting_body(&rig, &session).await;
    let pull = rig.command(
        &session,
        &rig.new_request_id(),
        entry_change(&target, false),
    );

    // Act: pull it back, then repeat the same request before and after a restart.
    let pulled = rig.ending(&sender, pull.clone()).await;
    let body_after_pull = read_whole_body(&rig, &sender, &session, &blob_id).await;
    let repeated = rig.ending(&sender, pull.clone()).await;
    let rig = rig.restart().await;
    let repeated_after_restart = rig.ending(&sender, pull).await;
    let body_after_restart = read_whole_body(&rig, &sender, &session, &blob_id).await;

    // Assert: the composer gets the body's reference, not a 256-byte preview as text.
    let CommandEnding::QueueChanged {
        change: QueueChange::PulledBack { parts },
        ..
    } = &pulled
    else {
        panic!("the pull-back answered {pulled:?}");
    };
    let [PulledBackPart::ByReference { preview, body_ref }] = parts.as_slice() else {
        panic!("a staged prompt comes back by reference: {parts:?}");
    };
    assert!(
        preview.len() < body.len() && body.starts_with(preview.as_str()),
        "the preview is the body's start: {} bytes",
        preview.len()
    );
    assert_eq!(body_ref.blob_id, blob_id);
    assert_eq!(body_ref.full_bytes.get(), 2048);
    assert_eq!(body_ref.sha256_hex, sha256_hex(body.as_bytes()));
    let whole = BodyRangeBody::Range {
        offset: 0,
        total_bytes: 2048,
        bytes: body.as_bytes().to_vec(),
    };
    assert_eq!(
        body_after_pull, whole,
        "the pulled-back body stays readable"
    );
    assert_eq!(repeated, pulled, "a repeat gets the first answer (R60)");
    assert_eq!(
        repeated_after_restart, pulled,
        "a repeat after a restart gets the first answer (R60)"
    );
    assert_eq!(
        body_after_restart, whole,
        "the restart's sweep keeps a pulled-back body"
    );
}

#[tokio::test]
async fn a_delivered_staged_preview_reports_the_whole_messages_size() {
    let rig = Rig::open().await;
    let shared = workspace(1);
    let session = rig.add_session("preview-size", Some(&shared)).await;
    let sender = driver(person(2), &shared);
    rig.agent.begin_turn("turn-running".parse().expect("turn"));
    let body = two_kib_body(3);
    let (id, queued) = stage(&rig, &sender, &session, &body).await;
    assert!(matches!(queued, CommandEnding::Queued { .. }));

    rig.end_turn(&session).await;

    let sent = rig.agent.prompt_for(&id).expect("staged prompt delivered");
    assert_eq!(sent.text, body);
    let preview = sent.user_message.text;
    assert_eq!(preview.text(), body.get(..256).expect("ASCII prefix"));
    assert_eq!(preview.full_bytes(), Some(2048_u64.into()));
    assert_eq!(
        sent.user_message
            .body_ref
            .expect("reference")
            .full_bytes
            .get(),
        2048
    );
}

#[tokio::test]
async fn a_staged_text_that_fills_the_preview_exactly_is_whole() {
    let rig = Rig::open().await;
    let shared = workspace(1);
    let session = rig.add_session("exact-preview", Some(&shared)).await;
    let sender = driver(person(2), &shared);
    rig.agent.begin_turn("turn-running".parse().expect("turn"));
    let body = "é".repeat(128);
    let (id, queued) = stage(&rig, &sender, &session, &body).await;
    assert!(matches!(queued, CommandEnding::Queued { .. }));

    rig.end_turn(&session).await;

    let sent = rig.agent.prompt_for(&id).expect("text delivered");
    assert_eq!(sent.text, body);
    assert_eq!(sent.user_message.text, BoundedText::whole(body));
}

#[tokio::test]
async fn a_delivered_non_text_body_keeps_the_whole_file_name_and_size_on_the_reference() {
    let rig = Rig::open().await;
    let shared = workspace(1);
    let session = rig.add_session("file-preview", Some(&shared)).await;
    let sender = driver(person(2), &shared);
    rig.agent.begin_turn("turn-running".parse().expect("turn"));
    let body = format!("%PDF-1.7\n{}\n%%EOF", two_kib_body(4));
    let (id, queued) = {
        let deadline = rig.now_ms() + 3_600_000;
        stage_body(&rig, &sender, &session, &body, deadline, false).await
    };
    assert!(matches!(queued, CommandEnding::Queued { .. }));

    rig.end_turn(&session).await;

    let sent = rig.agent.prompt_for(&id).expect("file delivered");
    assert_eq!(sent.text, body);
    assert_eq!(sent.user_message.text, BoundedText::whole("report.pdf"));
    let item = rig
        .writer
        .request_events(&session.key, id.as_str())
        .await
        .expect("receipt")
        .into_iter()
        .find_map(|event| match event.record.payload {
            SessionLogEventPayload::ItemFinished { item } => Some(item),
            _ => None,
        })
        .expect("saved user item");
    let ItemBody::User {
        body:
            UserBody::Message {
                text,
                body_ref: Some(reference),
                ..
            },
    } = item.body
    else {
        panic!("expected a user message with a file reference");
    };
    assert_eq!(text, sent.user_message.text);
    assert_eq!(reference.name, "report.pdf");
    assert_eq!(
        reference.full_bytes.get(),
        u64::try_from(body.len()).expect("size")
    );
    assert_eq!(Some(reference), sent.user_message.body_ref);
}

#[tokio::test]
async fn deleting_a_waiting_staged_prompt_still_releases_its_body() {
    // Arrange: a staged prompt waits behind a running turn.
    let rig = Rig::open().await;
    let shared = workspace(1);
    let session = rig.add_session("deleted", Some(&shared)).await;
    let sender = driver(person(2), &shared);
    rig.agent.begin_turn("turn-running".parse().expect("turn"));
    let (target, queued) = stage(&rig, &sender, &session, &two_kib_body(1)).await;
    assert!(matches!(queued, CommandEnding::Queued { .. }), "{queued:?}");
    let blob_id = waiting_body(&rig, &session).await;

    // Act: delete it.
    let deleted = rig
        .ending(
            &sender,
            rig.command(&session, &rig.new_request_id(), entry_change(&target, true)),
        )
        .await;

    // Assert: the entry is gone and its body released, its reference kept (R78).
    assert!(
        matches!(
            deleted,
            CommandEnding::QueueChanged {
                change: QueueChange::Deleted,
                ..
            }
        ),
        "{deleted:?}"
    );
    assert_eq!(
        rig.writer
            .read_body_blob(&session.key, &blob_id, 0, None)
            .await
            .expect("read"),
        BodyBlobRead::Released
    );
}

/// Oracle: R67, R79, D43 — a pull-back hands the prompt back, whole body included, so only a
/// caller who may read the session as well as drive it is admitted. A drive-only caller gets
/// the one refusal, and nothing is written or changed; a reader who drives gets it whole.
#[tokio::test]
async fn pulling_back_a_waiting_prompt_needs_read_as_well_as_drive() {
    // Arrange: a staged prompt waits behind a running turn.
    let rig = Rig::open().await;
    let shared = workspace(1);
    let session = rig.add_session("pull-needs-read", Some(&shared)).await;
    let sender = driver(person(2), &shared);
    rig.agent.begin_turn("turn-running".parse().expect("turn"));
    let body = two_kib_body(2);
    let (target, queued) = stage(&rig, &sender, &session, &body).await;
    assert!(matches!(queued, CommandEnding::Queued { .. }), "{queued:?}");
    let blob_id = waiting_body(&rig, &session).await;
    let waiting_before = rig.waiting(&session).await;
    let newest_before = rig.newest(&session).await;

    // Act: a drive-only caller asks first, then the reader who drives.
    let drive_only_answer = rig
        .submit(
            &drive_only(person(3), &shared),
            rig.command(
                &session,
                &rig.new_request_id(),
                entry_change(&target, false),
            ),
        )
        .await;
    let waiting_after_refusal = rig.waiting(&session).await;
    let newest_after_refusal = rig.newest(&session).await;
    let pulled = rig
        .ending(
            &sender,
            rig.command(
                &session,
                &rig.new_request_id(),
                entry_change(&target, false),
            ),
        )
        .await;

    // Assert: the drive-only caller is refused and nothing moved.
    assert_eq!(drive_only_answer, CommandResponse::Refused);
    assert_eq!(newest_after_refusal, newest_before, "nothing was written");
    assert_eq!(
        waiting_after_refusal, waiting_before,
        "the entry still waits"
    );
    // Assert: the reader who drives gets the prompt back by reference and its whole body.
    let CommandEnding::QueueChanged {
        change: QueueChange::PulledBack { parts },
        ..
    } = &pulled
    else {
        panic!("the pull-back answered {pulled:?}");
    };
    assert!(
        matches!(parts.as_slice(), [PulledBackPart::ByReference { body_ref, .. }] if body_ref.blob_id == blob_id),
        "{parts:?}"
    );
    assert_eq!(
        read_whole_body(&rig, &sender, &session, &blob_id).await,
        BodyRangeBody::Range {
            offset: 0,
            total_bytes: 2048,
            bytes: body.as_bytes().to_vec(),
        }
    );
}

#[tokio::test]
async fn waiting_prompts_kept_by_reference_count_their_whole_bodies_against_the_session_cap() {
    // Arrange: each 2 KiB body fits the 3,000-byte cap alone, and so would both previews;
    // the two bodies together do not.
    let rig = Rig::open_with(CommandLimits {
        max_waiting_bytes: 3_000,
        ..CommandLimits::default()
    })
    .await;
    let shared = workspace(1);
    let session = rig.add_session("session-cap", Some(&shared)).await;
    let sender = driver(person(2), &shared);
    rig.agent.begin_turn("turn-running".parse().expect("turn"));

    // Act
    let (_, first) = stage(&rig, &sender, &session, &two_kib_body(2)).await;
    let (_, second) = stage(&rig, &sender, &session, &two_kib_body(3)).await;

    // Assert
    assert!(matches!(first, CommandEnding::Queued { .. }), "{first:?}");
    assert!(refused_queue_full(&second), "{second:?}");
    assert_eq!(rig.waiting(&session).await.len(), 1, "only the first waits");
}

#[tokio::test]
async fn every_sessions_waiting_prompts_together_stay_under_the_global_cap() {
    // Arrange: each session's cap holds two 2 KiB bodies; the Router's global cap holds
    // fewer than three across sessions.
    let rig = Rig::open_with(CommandLimits {
        max_waiting_bytes: 5_000,
        max_waiting_bytes_global: 6_000,
        ..CommandLimits::default()
    })
    .await;
    let shared = workspace(1);
    let first_session = rig.add_session("global-first", Some(&shared)).await;
    let second_session = rig.add_session("global-second", Some(&shared)).await;
    let sender = driver(person(2), &shared);
    rig.agent.begin_turn("turn-running".parse().expect("turn"));

    // Act: two bodies wait in the first session, then one more is sent to the second.
    let (_, first) = stage(&rig, &sender, &first_session, &two_kib_body(4)).await;
    let (_, second) = stage(&rig, &sender, &first_session, &two_kib_body(5)).await;
    let (_, third) = stage(&rig, &sender, &second_session, &two_kib_body(6)).await;

    // Assert: the second session is under its own cap, yet the global cap refuses it.
    assert!(matches!(first, CommandEnding::Queued { .. }), "{first:?}");
    assert!(matches!(second, CommandEnding::Queued { .. }), "{second:?}");
    assert!(refused_queue_full(&third), "{third:?}");
    assert!(rig.waiting(&second_session).await.is_empty());
    assert_eq!(
        rig.writer.total_waiting_bytes().await.expect("total"),
        4096,
        "only the first session's two bodies wait"
    );
}

#[tokio::test]
async fn archive_releases_a_queued_body_only_after_its_failure_is_durable() {
    use sqlx::Connection as _;
    let rig = Rig::open().await;
    let who = driver(person(1), &workspace(1));
    let session = rig.add_session("archived", Some(&workspace(1))).await;
    rig.agent.begin_turn("busy".parse().expect("turn"));
    let (id, answer) = stage(&rig, &who, &session, &two_kib_body(1)).await;
    assert!(matches!(answer, CommandEnding::Queued { .. }));
    let blob = waiting_body(&rig, &session).await;
    let mut conn = sqlx::SqliteConnection::connect(&format!("sqlite://{}", rig.path.display()))
        .await
        .expect("open");
    sqlx::query("CREATE TRIGGER require_saved_ending BEFORE UPDATE OF released ON session_body_blobs
       WHEN NEW.released=1 AND NOT EXISTS (SELECT 1 FROM session_command_receipts
       WHERE session_log_id=NEW.session_log_id AND request_id=NEW.request_id AND receipt_state='failedBeforeEffect')
       BEGIN SELECT RAISE(ABORT, 'release before ending'); END").execute(&mut conn).await.expect("guard");
    conn.close().await.expect("close");
    rig.central.refuse_registrations(true);
    let archive = || {
        rig.command(
            &session,
            &rig.new_request_id(),
            CommandAction::ArchiveSession,
        )
    };
    assert!(matches!(
        rig.ending(&who, archive()).await,
        CommandEnding::MayHaveHappened { .. }
    ));
    assert!(matches!(
        rig.writer
            .read_body_blob(&session.key, &blob, 0, None)
            .await
            .expect("read"),
        BodyBlobRead::Bytes { .. }
    ));
    rig.central.refuse_registrations(false);
    assert!(matches!(
        rig.ending(&who, archive()).await,
        CommandEnding::Archived { .. }
    ));
    assert_eq!(
        rig.writer
            .receipt(&session.key, id.as_str())
            .await
            .expect("read")
            .expect("receipt")
            .refusal,
        Some(CommandRefusalCode::SessionArchived)
    );
    assert_eq!(
        rig.writer
            .read_body_blob(&session.key, &blob, 0, None)
            .await
            .expect("read"),
        BodyBlobRead::Released
    );
}
