//! What readers are told of commands (R71, R72, R80): every read reply lists the waiting
//! prompts read at its own cut, never one whose placement is in the log at or before that cut;
//! a follower who may drive sees each receipt's status with its request id, and a follower who
//! may only read sees a numbered step with no content, so the numbers stay continuous.

use switchboard_session_calls::{
    FollowFrame, FollowRequest, FollowStart, InspectRequest, ReadContractVersion,
    SessionCallResponse, SessionPosition, WaitingPromptState,
};
use switchboard_session_log::{
    AdmittedPart, AdmittedPrompt, CommandEvent, CommandReceipt, PromptVerb, QueuedAuthority,
    ReceiptAction, SessionLogEventPayload, WaitingState,
};
use switchboard_session_payloads::{CommandReceiptState, CommandRefusalCode, SessionEventPayload};
use switchboard_session_ports::{FollowFrames, SessionReadPort, VerifiedReadPrincipal};

use crate::v22_pages_against_live_writer::follow_from;

use crate::support::{
    Rig, TestSession, limit, newest_page, person, ticket_driver, ticket_reader, workspace,
};

pub(crate) const QUEUED: &str = "019f0000-0000-7000-8000-000000000101";

pub(crate) fn queued_prompt() -> SessionLogEventPayload {
    queued_prompt_at(1, "run the tests next", "row-3", WaitingState::Queued)
}

pub(crate) fn queued_prompt_at(
    queue_order: u32,
    text: &str,
    alias: &str,
    state: WaitingState,
) -> SessionLogEventPayload {
    SessionLogEventPayload::Command {
        command: CommandEvent::Queued {
            waiting_reason: None,
            receipt: CommandReceipt {
                sender: person(2).to_string().parse().expect("sender"),
                content_sha256: "a".repeat(64).parse().expect("digest"),
                action: ReceiptAction::Prompt {
                    prompt: AdmittedPrompt {
                        verb: PromptVerb::Queue,
                        model: None,
                        mode: None,
                        parts: vec![AdmittedPart::Text { text: text.into() }],
                        display_alias: Some(alias.into()),
                        sender_sequence: None,
                        expires_at_ms: u64::MAX,
                    },
                },
            },
            queue_order,
            state,
            authority: QueuedAuthority {
                person_id: person(2).to_string().parse().expect("sender"),
                ticket: None,
                workspaces: Vec::new(),
            },
        },
    }
}

async fn waiting_ids(
    rig: &Rig,
    principal: &VerifiedReadPrincipal,
    session: &TestSession,
) -> Vec<(String, WaitingPromptState)> {
    let response = rig
        .connect()
        .inspect(
            principal,
            InspectRequest {
                address: session.address.clone(),
                read_version: ReadContractVersion::SERVED,
            },
        )
        .await;
    let SessionCallResponse::Ok {
        waiting_prompts, ..
    } = response
    else {
        panic!("inspect answered {response:?}");
    };
    waiting_prompts
        .into_iter()
        .map(|prompt| (prompt.request_id.to_string(), prompt.state))
        .collect()
}

#[tokio::test]
async fn the_waiting_list_rides_every_reply_at_that_reply_s_own_cut() {
    let rig = Rig::open().await;
    let shared = workspace(1);
    let session = rig.add_session("waiting", Some(&shared), true).await;
    let reader = ticket_reader(person(3), &[&shared]);
    rig.save_command(&session, QUEUED, vec![queued_prompt()])
        .await;
    assert_eq!(
        waiting_ids(&rig, &reader, &session).await,
        [(QUEUED.to_owned(), WaitingPromptState::Queued)],
        "a reader who may read sees the waiting prompt with its id (R58)"
    );
    // A page pinned now keeps its cut.
    let pinned = newest_page(&rig.connect(), &reader, &session, 10).await;
    // The prompt is claimed and placed.
    rig.save_command(
        &session,
        QUEUED,
        vec![
            SessionLogEventPayload::Command {
                command: CommandEvent::Claimed {
                    turn_id: Some("turn-1".parse().expect("turn")),
                    admission_id: "admission".into(),
                },
            },
            SessionLogEventPayload::Command {
                command: CommandEvent::Placed {
                    turn_id: "turn-1".parse().expect("turn"),
                    item_id: "message-1".parse().expect("item"),
                },
            },
        ],
    )
    .await;
    assert_eq!(
        waiting_ids(&rig, &reader, &session).await,
        [],
        "a prompt whose placement is in the log is never listed (R72)"
    );
    let SessionCallResponse::Ok {
        waiting_prompts, ..
    } = pinned
    else {
        panic!("page answered {pinned:?}");
    };
    assert_eq!(
        waiting_prompts.len(),
        1,
        "the page pinned before the placement still lists the prompt at its cut"
    );
    let stranger = ticket_reader(person(4), &[&workspace(9)]);
    let refused = rig
        .connect()
        .inspect(
            &stranger,
            InspectRequest {
                address: session.address.clone(),
                read_version: ReadContractVersion::SERVED,
            },
        )
        .await;
    assert!(
        matches!(refused, SessionCallResponse::Ending { .. }),
        "no list and no sign of the session for a reader who may not read it"
    );
}

/// Every saved-event frame a follow from the start replays through the log's head: its number
/// and record. It awaits each frame, so a slow store delays the replay but never cuts it short.
async fn replayed(
    rig: &Rig,
    principal: &VerifiedReadPrincipal,
    session: &TestSession,
) -> Vec<(u64, String, SessionEventPayload)> {
    let head = rig
        .writer
        .head(&session.key)
        .await
        .expect("head")
        .expect("log");
    let mut frames = rig
        .connect()
        .follow(
            principal,
            FollowRequest {
                address: session.address.clone(),
                start: FollowStart::AfterPosition {
                    position: SessionPosition::SavedHistory {
                        history_id: head.history_id.as_str().parse().expect("history"),
                        event: 0.into(),
                    },
                },
                max_bytes: limit(1 << 20),
                read_version: ReadContractVersion::SERVED,
            },
        )
        .await;
    let mut seen: Vec<(u64, String, SessionEventPayload)> = Vec::new();
    while seen.last().map_or(0, |(number, ..)| *number) < head.newest_event_number {
        match frames.next_frame().await {
            Some(FollowFrame::Event {
                position: SessionPosition::SavedHistory { event, .. },
                record,
                ..
            }) => seen.push((event.get(), record.request_id, record.payload)),
            None | Some(FollowFrame::End { .. }) => break,
            Some(_) => {}
        }
    }
    seen
}

#[tokio::test]
async fn a_receipt_is_a_status_for_a_driver_and_an_empty_step_for_a_reader() {
    let rig = Rig::open().await;
    let shared = workspace(1);
    let session = rig.add_session("receipts", Some(&shared), true).await;
    rig.save_command(&session, QUEUED, vec![queued_prompt()])
        .await;
    rig.save_command(
        &session,
        QUEUED,
        vec![SessionLogEventPayload::TitleChanged {
            title: "Release prep".into(),
        }],
    )
    .await;

    let driver = replayed(&rig, &ticket_driver(person(2), &[&shared]), &session).await;
    assert_eq!(
        driver,
        [
            (
                1,
                QUEUED.to_owned(),
                SessionEventPayload::ReceiptStatus {
                    status: switchboard_session_payloads::CommandReceiptStatus {
                        waiting_reason: None,
                        state: CommandReceiptState::Queued,
                        turn_id: None,
                        refusal: None,
                    }
                }
            ),
            (
                2,
                QUEUED.to_owned(),
                SessionEventPayload::TitleChanged {
                    title: "Release prep".into()
                }
            ),
        ]
    );
    let reader = replayed(&rig, &ticket_reader(person(3), &[&shared]), &session).await;
    assert_eq!(
        reader.first(),
        Some(&(1, String::new(), SessionEventPayload::ReceiptStep)),
        "a read-only follower sees the step at its number, with nothing else (R80)"
    );
    assert_eq!(
        reader
            .iter()
            .map(|(number, ..)| *number)
            .collect::<Vec<_>>(),
        [1, 2],
        "the numbers stay continuous"
    );
}

// The closed CommandRefusalCode list shipped with readVersion 1. Keep the wire
// spellings independent of the Router enum so new reasons cannot pass by accident.
fn decode_v1_receipt(bytes: &[u8]) -> Result<serde_json::Value, &'static str> {
    const KNOWN: &[&str] = &[
        "requestIdConflict",
        "requestRetired",
        "requestExpired",
        "outOfOrder",
        "stateExpired",
        "sessionStateChanged",
        "turnRunning",
        "noRunningTurn",
        "turnEnded",
        "steerUnsupported",
        "queueFull",
        "versionMismatch",
        "turnAlreadyEnded",
        "recordingBehind",
        "stopNotSettled",
        "permissionWithdrawn",
        "forkUnsupported",
        "rewindUnsupported",
        "emptyTitle",
        "agentRenameUnsupported",
        "contentUnsupported",
        "promptTooLarge",
        "stageRetired",
        "stageMismatch",
        "historyNotRestored",
        "bodyHashMismatch",
        "unknownEntry",
    ];
    let frame: serde_json::Value = serde_json::from_slice(bytes).map_err(|_| "invalid JSON")?;
    let payload = &frame["record"]["payload"];
    if frame["kind"] != "event" || payload["kind"] != "receiptStatus" {
        return Err("expected a receipt event");
    }
    let status = payload["status"].as_object().ok_or("missing status")?;
    if let Some(reason) = status.get("refusal")
        && !reason.as_str().is_some_and(|name| KNOWN.contains(&name))
    {
        return Err("unknown v1 refusal");
    }
    Ok(frame)
}

#[tokio::test]
async fn v1_and_v2_follow_the_same_live_and_replayed_refusals_without_losing_positions() {
    use serde_json::json;
    use switchboard_session_payloads::CommandRefusalCode as Reason;
    let rig = Rig::open().await;
    let shared = workspace(1);
    let session = rig.add_session("refusals", Some(&shared), true).await;
    let driver = ticket_driver(person(2), &[&shared]);
    let head = rig
        .writer
        .head(&session.key)
        .await
        .expect("head")
        .expect("log");
    let request = |read_version| FollowRequest {
        address: session.address.clone(),
        start: FollowStart::AfterPosition {
            position: SessionPosition::SavedHistory {
                history_id: head.history_id.as_str().parse().expect("history"),
                event: 0.into(),
            },
        },
        max_bytes: limit(1 << 20),
        read_version,
    };
    let cases = [
        (Reason::CompactUnsupported, "compactUnsupported"),
        (Reason::SessionClosed, "sessionClosed"),
        (Reason::SessionEnded, "sessionEnded"),
        (Reason::SessionArchived, "sessionArchived"),
        (Reason::ForkUnavailable, "forkUnavailable"),
        (Reason::ForkRefused, "forkRefused"),
        (Reason::ForkUnsupported, "forkUnsupported"),
    ];
    for live in [true, false] {
        let first = rig.connect();
        let second = rig.connect();
        let mut v1 = first
            .follow(&driver, request(ReadContractVersion::V1))
            .await;
        let mut v2 = second
            .follow(&driver, request(ReadContractVersion::V2))
            .await;
        for (index, (reason, name)) in cases.into_iter().enumerate() {
            let number = index + 1;
            let request_id = format!("019f0000-0000-7000-8000-{number:012x}");
            if live {
                rig.save_command(
                    &session,
                    &request_id,
                    vec![SessionLogEventPayload::Command {
                        command: CommandEvent::Refused {
                            sender: person(2),
                            content_sha256: "a".repeat(64).parse().expect("digest"),
                            reason,
                        },
                    }],
                )
                .await;
            }
            let current = v2.next_frame().await.expect("v2 receipt");
            let previous = v1.next_frame().await.expect("v1 receipt");
            let current_bytes = serde_json::to_vec(&current).expect("encode v2");
            let previous_bytes = serde_json::to_vec(&previous).expect("encode v1");
            let mut expected = json!({
                "kind":"event", "ordinal":number,
                "position":{"kind":"savedHistory","historyId":head.history_id.as_str(),"event":number.to_string()},
                "record":{"formatVersion":1,"encoding":"plainJson","requestId":request_id,
                    "payload":{"kind":"receiptStatus","status":{"state":"refused","refusal":name}}}
            });
            assert_eq!(json!(current), expected);
            if name != "forkUnsupported" {
                assert_eq!(decode_v1_receipt(&current_bytes), Err("unknown v1 refusal"));
                expected["record"]["payload"]["status"] = json!({"state":"refused"});
            }
            let refusal = if name == "forkUnsupported" {
                r#","refusal":"forkUnsupported""#
            } else {
                ""
            };
            let history = head.history_id.as_str();
            let frozen = format!(
                r#"{{"kind":"event","ordinal":{number},"position":{{"kind":"savedHistory","historyId":"{history}","event":"{number}"}},"record":{{"formatVersion":1,"encoding":"plainJson","requestId":"{request_id}","payload":{{"kind":"receiptStatus","status":{{"state":"refused"{refusal}}}}}}}}}"#
            );
            assert_eq!(previous_bytes, frozen.as_bytes());
            assert_eq!(
                decode_v1_receipt(&previous_bytes).expect("v1 receipt must decode"),
                expected
            );
        }
    }
}

const NEXT: &str = "019f0000-0000-7000-8000-000000000102";

/// Request, place, version and state of each waiting prompt a fresh page shows, and the page's
/// follow start.
async fn queue_shown(
    rig: &Rig,
    principal: &VerifiedReadPrincipal,
    session: &TestSession,
) -> (Vec<(String, u32, u32, WaitingPromptState)>, FollowStart) {
    let response = newest_page(&rig.connect(), principal, session, 10).await;
    let SessionCallResponse::Ok {
        body,
        waiting_prompts,
        ..
    } = response
    else {
        panic!("page answered {response:?}");
    };
    let shown = waiting_prompts
        .into_iter()
        .map(|entry| {
            (
                entry.request_id.to_string(),
                entry.order.get(),
                entry.version.get(),
                entry.state,
            )
        })
        .collect();
    let start = FollowStart::AfterPage {
        history_id: body.history_id,
        as_of: body.as_of,
    };
    (shown, start)
}

/// Oracle: D47. A prompt the agent surely never got waits again in its place, and every
/// reader is told so: one that opened before the handover, one that opened between the
/// handover and the hand-back, and one that opens after it.
#[tokio::test]
async fn a_handed_back_prompt_waits_again_for_every_reader() {
    let rig = Rig::open().await;
    let shared = workspace(1);
    let session = rig.add_session("handed-back", Some(&shared), true).await;
    let driver = ticket_driver(person(2), &[&shared]);
    let reader = ticket_reader(person(3), &[&shared]);
    rig.save_command(&session, QUEUED, vec![queued_prompt()])
        .await;
    let next = queued_prompt_at(2, "then this", "row-4", WaitingState::Queued);
    rig.save_command(&session, NEXT, vec![next]).await;
    let queued = WaitingPromptState::Queued;
    let second = (NEXT.to_owned(), 2, 1, queued);
    let (before, start) = queue_shown(&rig, &driver, &session).await;
    assert_eq!(before, [(QUEUED.to_owned(), 1, 1, queued), second.clone()]);
    let connection = rig.connect();
    let mut driving = follow_from(&connection, &driver, &session, start.clone(), 1 << 20).await;
    let mut reading = follow_from(&connection, &reader, &session, start, 1 << 20).await;

    let claim = CommandEvent::Claimed {
        turn_id: Some("turn-1".parse().expect("turn")),
        admission_id: "not sent".into(),
    };
    let claimed = rig
        .save_command(
            &session,
            QUEUED,
            vec![SessionLogEventPayload::Command { command: claim }],
        )
        .await;
    let (between, late_start) = queue_shown(&rig, &driver, &session).await;
    assert_eq!(between, std::slice::from_ref(&second));
    let mut late = follow_from(&connection, &driver, &session, late_start, 1 << 20).await;
    let hand_back = CommandEvent::HandedBack {
        queue_order: 1,
        entry_version: 2,
        reason: CommandRefusalCode::TurnRunning,
    };
    let returned = rig
        .save_command(
            &session,
            QUEUED,
            vec![SessionLogEventPayload::Command { command: hand_back }],
        )
        .await;

    for (follow, expected) in [
        (
            &mut driving,
            vec![
                (claimed, CommandReceiptState::Claimed),
                (returned, CommandReceiptState::Queued),
            ],
        ),
        (&mut late, vec![(returned, CommandReceiptState::Queued)]),
    ] {
        for (number, state) in expected {
            let frame = follow.next_frame().await;
            assert!(
                matches!(&frame, Some(FollowFrame::Event {
                    position: SessionPosition::SavedHistory { event, .. },
                    record,
                    ..
                }) if event.get() == number && record.request_id == QUEUED
                    && matches!(&record.payload, SessionEventPayload::ReceiptStatus { status }
                        if status.state == state && status.refusal.is_none())),
                "{frame:?}"
            );
        }
    }
    for number in [claimed, returned] {
        let frame = reading.next_frame().await;
        assert!(
            matches!(&frame, Some(FollowFrame::Event {
                position: SessionPosition::SavedHistory { event, .. },
                record,
                ..
            }) if event.get() == number && record.request_id.is_empty()
                && record.payload == SessionEventPayload::ReceiptStep),
            "{frame:?}"
        );
    }
    for principal in [&driver, &reader] {
        let (after, _) = queue_shown(&rig, principal, &session).await;
        assert_eq!(
            after,
            [(QUEUED.to_owned(), 1, 2, queued), second.clone()],
            "in its old place, with the new version"
        );
    }
}

#[tokio::test]
async fn v1_keeps_literal_receipts_for_new_queue_events() {
    use switchboard_session_log::{QueuePauseReason, WaitingEntryChange};
    use switchboard_session_payloads::WaitingReason;
    let rig = Rig::open().await;
    let shared = workspace(1);
    let session = rig.add_session("old", Some(&shared), true).await;
    let driver = ticket_driver(person(2), &[&shared]);
    let history = rig
        .writer
        .head(&session.key)
        .await
        .expect("read")
        .expect("head")
        .history_id;
    let mut follow = rig
        .connect()
        .follow(
            &driver,
            FollowRequest {
                address: session.address.clone(),
                read_version: ReadContractVersion::V1,
                max_bytes: limit(1 << 20),
                start: FollowStart::AfterPosition {
                    position: SessionPosition::SavedHistory {
                        history_id: history.as_str().parse().expect("history"),
                        event: 0.into(),
                    },
                },
            },
        )
        .await;
    let mut behind = queued_prompt_at(2, "after", "row-4", WaitingState::Paused);
    let SessionLogEventPayload::Command {
        command: CommandEvent::Queued { waiting_reason, .. },
    } = &mut behind
    else {
        panic!("queued")
    };
    *waiting_reason = Some(WaitingReason::BehindHeld);
    let event = |command| SessionLogEventPayload::Command { command };
    for (index, (request, payload, state)) in [
        (QUEUED, queued_prompt(), "queued"),
        (
            "",
            event(CommandEvent::QueuePaused {
                reason: QueuePauseReason::SessionClosed,
                waiting_reason: Some(WaitingReason::SessionClosed),
            }),
            "paused",
        ),
        (NEXT, behind, "paused"),
        (
            QUEUED,
            event(CommandEvent::EntryChanged {
                target_request_id: QUEUED.parse().expect("id"),
                change: WaitingEntryChange::Released,
            }),
            "queued",
        ),
        (
            QUEUED,
            event(CommandEvent::EntryChanged {
                target_request_id: QUEUED.parse().expect("id"),
                change: WaitingEntryChange::Held {
                    reason: WaitingReason::ContentUnsupported,
                },
            }),
            "paused",
        ),
        (
            NEXT,
            event(CommandEvent::EntryChanged {
                target_request_id: NEXT.parse().expect("id"),
                change: WaitingEntryChange::Released,
            }),
            "queued",
        ),
        (
            NEXT,
            event(CommandEvent::Claimed {
                turn_id: None,
                admission_id: "unknown".into(),
            }),
            "claimed",
        ),
        (
            NEXT,
            event(CommandEvent::EntryChanged {
                target_request_id: NEXT.parse().expect("id"),
                change: WaitingEntryChange::Held {
                    reason: WaitingReason::MayHaveBeenSent,
                },
            }),
            "claimed",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        rig.save_command(&session, request, vec![payload]).await;
        let ordinal = index + 1;
        let id = history.as_str();
        let frozen = format!(
            r#"{{"kind":"event","ordinal":{ordinal},"position":{{"kind":"savedHistory","historyId":"{id}","event":"{ordinal}"}},"record":{{"formatVersion":1,"encoding":"plainJson","requestId":"{request}","payload":{{"kind":"receiptStatus","status":{{"state":"{state}"}}}}}}}}"#
        );
        let frame = follow.next_frame().await.expect("receipt");
        assert_eq!(serde_json::to_vec(&frame).expect("wire"), frozen.as_bytes());
    }
}

#[tokio::test]
async fn v1_live_receipt_for_a_file_prompt_never_reveals_an_attachment_id() {
    let rig = Rig::open().await;
    let w = workspace(1);
    let session = rig.add_session("file-follow", Some(&w), true).await;
    let driver = ticket_driver(person(2), &[&w]);
    let head = rig
        .writer
        .head(&session.key)
        .await
        .expect("read")
        .expect("head");
    let mut follow = rig
        .connect()
        .follow(
            &driver,
            FollowRequest {
                address: session.address.clone(),
                read_version: ReadContractVersion::V1,
                max_bytes: limit(1 << 20),
                start: FollowStart::AfterPosition {
                    position: SessionPosition::SavedHistory {
                        history_id: head.history_id.as_str().parse().expect("history"),
                        event: 0.into(),
                    },
                },
            },
        )
        .await;
    let mut payload = queued_prompt();
    let SessionLogEventPayload::Command {
        command: CommandEvent::Queued { receipt, .. },
    } = &mut payload
    else {
        panic!("queued")
    };
    let file = rig
        .writer
        .store_upload(
            &head.session_log_id,
            switchboard_session_log::attachment_records::Upload {
                request_id: NEXT.into(),
                sender: receipt.sender.clone(),
                name: "a.png".into(),
                media_type: "image/png".into(),
                raw_hash: vec![0; 64],
                encoded_hash: "a".repeat(64).parse().expect("hash"),
                encoded_len: 12,
                body: vec![1; 8],
            },
        )
        .await
        .expect("upload")
        .expect("stored");
    let ReceiptAction::Prompt { prompt } = &mut receipt.action else {
        panic!("prompt")
    };
    prompt.parts.push(AdmittedPart::Attachment {
        attachment_id: file.id.clone(),
        name: "a.png".into(),
        media_type: "image/png".into(),
        bytes: 8,
    });
    rig.save_command(&session, QUEUED, vec![payload]).await;
    let frame = follow.next_frame().await.expect("receipt");
    let wire = serde_json::to_value(frame).expect("json");
    assert_eq!(
        wire["record"]["payload"],
        serde_json::json!({"kind":"receiptStatus","status":{"state":"queued"}})
    );
    assert!(!wire.to_string().contains(file.id.as_str()));
}
