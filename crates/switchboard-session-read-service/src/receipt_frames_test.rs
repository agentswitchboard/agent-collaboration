use switchboard_session_calls::ReadContractVersion;
use switchboard_session_log::{
    AdmittedPart, AdmittedPrompt, CommandEndOutcome, CommandEvent, CommandReceipt, PromptVerb,
    QueuedAuthority, ReceiptAction, SessionLogEventPayload, WaitingState,
};
use switchboard_session_payloads::{CommandReceiptState, CommandRefusalCode, SessionEventPayload};

use super::{ReceiptDetail, published_record};

const REQUEST: &str = "019f0000-0000-7000-8000-000000000101";

fn queued() -> SessionLogEventPayload {
    SessionLogEventPayload::Command {
        command: CommandEvent::Queued {
            waiting_reason: None,
            receipt: CommandReceipt {
                sender: "019f0000-0000-7000-8000-0000000000aa".parse().unwrap(),
                content_sha256: "a".repeat(64).parse().unwrap(),
                action: ReceiptAction::Prompt {
                    prompt: AdmittedPrompt {
                        verb: PromptVerb::Queue,
                        model: None,
                        mode: None,
                        parts: vec![AdmittedPart::Text {
                            text: "secret plan".into(),
                        }],
                        display_alias: None,
                        sender_sequence: None,
                        expires_at_ms: 1,
                    },
                },
            },
            queue_order: 1,
            state: WaitingState::Queued,
            authority: QueuedAuthority {
                person_id: "019f0000-0000-7000-8000-0000000000aa".parse().unwrap(),
                ticket: None,
                workspaces: Vec::new(),
            },
        },
    }
}

#[test]
fn a_reader_who_may_only_read_sees_a_receipt_as_a_step_with_no_content() {
    let record = published_record(
        REQUEST,
        &queued(),
        ReceiptDetail::StepOnly(ReadContractVersion::V2),
    )
    .unwrap();
    assert_eq!(record.payload, SessionEventPayload::ReceiptStep);
    assert_eq!(record.request_id, "", "not even the request id");
    let wire = serde_json::to_string(&record).unwrap();
    for leak in ["secret", "019f0000-0000-7000-8000-0000000000aa", REQUEST] {
        assert!(!wire.contains(leak), "{leak} in {wire}");
    }
}

#[test]
fn a_reader_who_may_drive_sees_the_status_and_request_id_but_never_the_prompt() {
    let record = published_record(
        REQUEST,
        &queued(),
        ReceiptDetail::Status(ReadContractVersion::SERVED),
    )
    .unwrap();
    let SessionEventPayload::ReceiptStatus { status } = &record.payload else {
        panic!("{record:?}");
    };
    assert_eq!(status.state, CommandReceiptState::Queued);
    assert_eq!(record.request_id, REQUEST);
    let wire = serde_json::to_string(&record).unwrap();
    assert!(
        !wire.contains("secret"),
        "the raw request never travels (R71)"
    );
}

#[test]
fn v1_receipts_keep_the_status_but_omit_saved_session_refusal_codes() {
    use CommandRefusalCode::{SessionArchived, SessionClosed, TurnRunning};

    for (reason, expected_refusal) in [
        (SessionClosed, None),
        (SessionArchived, None),
        (TurnRunning, Some(TurnRunning)),
    ] {
        for (command, expected_state) in [
            (
                CommandEvent::Refused {
                    sender: "019f0000-0000-7000-8000-0000000000aa".parse().unwrap(),
                    content_sha256: "a".repeat(64).parse().unwrap(),
                    reason,
                },
                CommandReceiptState::Refused,
            ),
            (
                CommandEvent::Ended {
                    outcome: CommandEndOutcome::FailedBeforeEffect { reason },
                },
                CommandReceiptState::FailedBeforeEffect,
            ),
        ] {
            let payload = SessionLogEventPayload::Command { command };
            let record = published_record(
                REQUEST,
                &payload,
                ReceiptDetail::Status(ReadContractVersion::V1),
            )
            .unwrap();
            let step = published_record(
                REQUEST,
                &payload,
                ReceiptDetail::StepOnly(ReadContractVersion::V2),
            )
            .unwrap();

            let SessionEventPayload::ReceiptStatus { status } = &record.payload else {
                panic!("{record:?}");
            };
            assert_eq!(record.request_id, REQUEST);
            assert_eq!(status.state, expected_state);
            assert_eq!(status.refusal, expected_refusal);
            let wire = serde_json::to_string(&record).unwrap();
            if expected_refusal.is_none() {
                for field in ["refusal", "sessionClosed", "sessionArchived"] {
                    assert!(!wire.contains(field), "{field} in {wire}");
                }
            } else {
                assert!(wire.contains(r#""refusal":"turnRunning""#), "{wire}");
            }
            assert_eq!(step.payload, SessionEventPayload::ReceiptStep);
            assert_eq!(step.request_id, "");
        }
    }
}

#[test]
fn a_hand_back_publishes_only_the_existing_queued_status() {
    let payload = SessionLogEventPayload::Command {
        command: CommandEvent::HandedBack {
            queue_order: 4,
            entry_version: 8,
            reason: switchboard_session_payloads::CommandRefusalCode::TurnRunning,
        },
    };
    for detail in [
        ReceiptDetail::Status(ReadContractVersion::V1),
        ReceiptDetail::Status(ReadContractVersion::V2),
        ReceiptDetail::StepOnly(ReadContractVersion::V2),
    ] {
        assert_eq!(
            published_record(REQUEST, &payload, detail),
            published_record(REQUEST, &queued(), detail)
        );
    }
}

#[test]
fn a_title_change_is_published_and_version_one_skips_turn_events() {
    let title = SessionLogEventPayload::TitleChanged {
        title: "Release prep".into(),
    };
    assert_eq!(
        published_record(
            REQUEST,
            &title,
            ReceiptDetail::StepOnly(ReadContractVersion::V2)
        )
        .unwrap()
        .payload,
        SessionEventPayload::TitleChanged {
            title: "Release prep".into()
        }
    );
    let turn = SessionLogEventPayload::TurnStarted {
        turn_id: "turn-1".parse().unwrap(),
    };
    assert_eq!(
        published_record("", &turn, ReceiptDetail::Status(ReadContractVersion::V1)),
        None
    );
}

#[test]
fn a_failed_claim_keeps_its_state_when_the_old_follower_cannot_read_the_reason() {
    use switchboard_session_log::CommandEndOutcome;
    use switchboard_session_payloads::CommandRefusalCode;
    for reason in [
        CommandRefusalCode::SessionClosed,
        CommandRefusalCode::SessionArchived,
        CommandRefusalCode::ForkUnavailable,
        CommandRefusalCode::ForkRefused,
    ] {
        let event = SessionLogEventPayload::Command {
            command: CommandEvent::Ended {
                outcome: CommandEndOutcome::FailedBeforeEffect { reason },
            },
        };
        for (version, expected) in [
            (ReadContractVersion::V1, None),
            (ReadContractVersion::V2, Some(reason)),
        ] {
            let record = published_record(REQUEST, &event, ReceiptDetail::Status(version)).unwrap();
            let SessionEventPayload::ReceiptStatus { status } = record.payload else {
                panic!("expected receipt status")
            };
            assert_eq!(status.state, CommandReceiptState::FailedBeforeEffect);
            assert_eq!(status.refusal, expected);
        }
    }
}

#[test]
fn lost_turns_and_unbound_approval_hints_disclose_only_their_session_state() {
    let lost = SessionLogEventPayload::TurnEnded {
        turn_id: "turn".parse().unwrap(),
        outcome: switchboard_session_log::TurnEndOutcome::Lost,
    };
    let unbound = SessionLogEventPayload::ApprovalWaitOpened {
        private_ref: "private".into(),
        item_id: Some("private-item".parse().unwrap()),
        turn_id: None,
    };
    for (event, expected) in [
        (
            lost,
            serde_json::json!({"kind":"turnChanged","state":"ended","outcome":"lost","turnId":"turn"}),
        ),
        (unbound, serde_json::json!({"kind":"approvalsChanged"})),
    ] {
        for view in [ReceiptDetail::Status, ReceiptDetail::StepOnly] {
            assert!(published_record(REQUEST, &event, view(ReadContractVersion::V1)).is_none());
            let record = published_record(REQUEST, &event, view(ReadContractVersion::V2)).unwrap();
            assert!(record.request_id.is_empty());
            assert_eq!(serde_json::to_value(record.payload).unwrap(), expected);
        }
    }
}
