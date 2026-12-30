use super::*;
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
                side_lease_id: None,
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
                side_lease_id: None,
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
