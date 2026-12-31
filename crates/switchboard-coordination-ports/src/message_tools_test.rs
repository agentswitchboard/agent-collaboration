#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

use std::collections::BTreeSet;

use serde_json::json;
use workspace_model::central_mail::{CentralMailRefusal, MessageRefusal};

use super::*;

#[test]
fn message_contract_keeps_exact_pair_and_distinct_outcomes() {
    let parsed: MessageSendArguments = serde_json::from_value(json!({
        "callerSessionId":"fixture-caller",
        "to":{"machineId":"019a0000-0000-7000-8000-000000000001","sessionId":"fixture-target"},
        "body":"hello",
        "requestId":"019a0000-0000-7000-8000-000000000002"
    }))
    .unwrap();
    let parsed_json = serde_json::to_value(&parsed).unwrap();
    for invalid in [
        json!({"endpoint":{"serviceId":"fixture","endpointId":"fixture"},"sessionId":"fixture-target"}),
        json!({"machineId":"019a0000-0000-7000-8000-000000000001","sessionId":"fixture-target","endpointId":"extra"}),
    ] {
        let mut trial = parsed_json.clone();
        trial["to"] = invalid;
        assert!(serde_json::from_value::<MessageSendArguments>(trial).is_err());
    }
    let mut invalid = parsed_json.clone();
    invalid["sessionProof"] = json!({"kind":"notYet"});
    assert!(serde_json::from_value::<MessageSendArguments>(invalid).is_err());
    let mut invalid = parsed_json;
    invalid["requestId"] = json!("00000000-0000-4000-8000-000000000002");
    assert!(serde_json::from_value::<MessageSendArguments>(invalid).is_err());

    let front = [
        MessageFrontRefusal::AwaitingFirstRead,
        MessageFrontRefusal::NotEnrolled,
        MessageFrontRefusal::EnrollmentEnded,
        MessageFrontRefusal::MetadataUnreadable,
        MessageFrontRefusal::Starting,
        MessageFrontRefusal::Restarting,
        MessageFrontRefusal::EnrollmentMismatch,
        MessageFrontRefusal::ShuttingDown,
        MessageFrontRefusal::CouldNotStart,
    ]
    .map(MessageToolRefusal::Front);
    let custody = [
        MessageSubmitRefusal::CentralUnavailable,
        MessageSubmitRefusal::SessionNotAdmitted,
        MessageSubmitRefusal::OutboxUnavailable,
        MessageSubmitRefusal::RequestIdConflict,
        MessageSubmitRefusal::UnstampedMessageRequired,
        MessageSubmitRefusal::TooLargeToSend,
        MessageSubmitRefusal::InvalidSendTime,
        MessageSubmitRefusal::UnmeasurableWrite,
        MessageSubmitRefusal::InvalidRequest,
    ]
    .map(MessageToolRefusal::Submission);
    let central = [
        CentralMailRefusal::NotSession,
        CentralMailRefusal::UnknownSession { target: parsed.to },
    ]
    .map(|reason| MessageToolRefusal::Recorded(MessageWriteRefusal::CentralMail(reason)));
    let mut text = BTreeSet::new();
    let mut wire = BTreeSet::new();
    for refusal in front.into_iter().chain(custody).chain(central) {
        assert!(
            text.insert(refusal.to_string()),
            "duplicate refusal words: {refusal:?}"
        );
        let encoded = serde_json::to_string(&refusal).unwrap();
        assert_eq!(
            serde_json::from_str::<MessageToolRefusal>(&encoded).unwrap(),
            refusal
        );
        assert!(wire.insert(encoded));
    }
    let mark = "2026-11-23T02:00:00Z".parse().unwrap();
    let status = MessageToolResult::Returned(MessageWriteStatus::InOutbox { flush_at: mark });
    assert_eq!(
        message_status_text(&status),
        "In outbox. Leaves at 2026-11-23T02:00:00+00:00."
    );
    assert_eq!(
        message_status_text(&MessageToolResult::Returned(MessageWriteStatus::InFlight)),
        "Being sent to central. No answer yet.",
    );
    assert_eq!(
        message_status_text(&MessageToolResult::Returned(
            MessageWriteStatus::StatusUnavailable
        )),
        "Status unavailable.",
    );
}

#[test]
fn accepted_write_words_report_what_central_has_confirmed() {
    let message_id: MessageId = "019a0000-0000-7000-8000-000000000003".parse().unwrap();
    let at = "2026-11-23T02:00:00Z".parse().unwrap();
    for (delivery, words) in [
        (
            MessageDeliveryObservation::Unknown,
            "Delivery not known yet.",
        ),
        (
            MessageDeliveryObservation::Checked(MessageStatus::Sent {
                deadline_passed: false,
            }),
            "Central has no delivery confirmation from the recipient's Mac.",
        ),
        (
            MessageDeliveryObservation::Checked(MessageStatus::Delivered {
                arrived_at: at,
                deadline_passed: false,
            }),
            "Delivered to the recipient's Mac.",
        ),
        (
            MessageDeliveryObservation::Checked(MessageStatus::Sent {
                deadline_passed: true,
            }),
            "Central has no delivery confirmation from the recipient's Mac. The delivery window ended without confirmation.",
        ),
        (
            MessageDeliveryObservation::Checked(MessageStatus::Delivered {
                arrived_at: at,
                deadline_passed: true,
            }),
            "Delivered to the recipient's Mac. The delivery window ended without confirmation; the message stays readable in the inbox.",
        ),
        (
            MessageDeliveryObservation::Checked(MessageStatus::Seen { completed_at: at }),
            "Seen: the recipient session was told or has read it.",
        ),
        (
            MessageDeliveryObservation::Checked(MessageStatus::NotFound {}),
            "Central has no record of this message.",
        ),
    ] {
        let result = MessageToolResult::Returned(MessageWriteStatus::Answered {
            message_id: message_id.clone(),
            delivery,
        });
        assert_eq!(
            message_status_text(&result),
            format!("Accepted by central. Message id {message_id}.\n{words}")
        );
    }
}

#[test]
fn status_words_distinguish_a_wait_from_the_end_of_notice_attempts() {
    use workspace_model::message_wait::{MessageStatusDetail, MessageWait, MessageWaitReason};
    let arrived_at = "2026-12-25T14:17:00Z".parse().unwrap();
    for (deadline_passed, reason, words) in [
        (
            false,
            MessageWaitReason::NotOpen,
            "Not shown yet: the session is not open. Still trying until 2026-12-25 14:32 UTC; the message stays readable in the inbox.",
        ),
        (
            false,
            MessageWaitReason::NoWayIn,
            "Not shown yet: the Router can't reach this chat from outside; it sees the message when it reads its inbox. Still trying until 2026-12-25 14:32 UTC; the message stays readable in the inbox.",
        ),
        (
            false,
            MessageWaitReason::WaitingForApproval,
            "Not shown yet: the session waits for an approval or a sign-in. Still trying until 2026-12-25 14:32 UTC; the message stays readable in the inbox.",
        ),
        (
            true,
            MessageWaitReason::NotOpen,
            "Not shown by 2026-12-25 14:32 UTC: the session is not open. The message stays readable in the inbox.",
        ),
    ] {
        let detail = MessageStatusDetail {
            status: MessageStatus::Delivered {
                arrived_at,
                deadline_passed,
            },
            wait: Some(MessageWait {
                reason,
                observed_at: arrived_at,
            }),
            cutoff: "2026-12-25T14:32:00Z".parse().unwrap(),
        };
        let answer = MessageToolResult::Returned(MessageWriteStatus::Answered {
            message_id: "019a0000-0000-7000-8000-000000000003".parse().unwrap(),
            delivery: MessageDeliveryObservation::Detailed(detail),
        });
        assert!(
            message_status_text(&answer)
                .ends_with(&format!("Delivered to the recipient's Mac. {words}"))
        );
    }
}

#[test]
fn status_words_take_every_time_from_the_stored_cutoff() {
    use workspace_model::message_wait::MessageStatusDetail;
    let arrived_at = "2026-12-25T14:17:00Z".parse().unwrap();
    // One message accepted with fifteen minutes, one with seven days.
    for (cutoff, shown) in [
        ("2026-12-25T14:32:00Z", "2026-12-25 14:32 UTC"),
        ("2027-01-01T14:17:00Z", "2027-01-01 14:17 UTC"),
    ] {
        for (status, words) in [
            (
                MessageStatus::Sent {
                    deadline_passed: false,
                },
                format!("Still trying until {shown}."),
            ),
            (
                MessageStatus::Sent {
                    deadline_passed: true,
                },
                format!("Not delivered by {shown}."),
            ),
            (
                MessageStatus::Delivered {
                    arrived_at,
                    deadline_passed: false,
                },
                format!(
                    "Not shown yet. Still trying until {shown}; the message stays readable in the inbox."
                ),
            ),
            (
                MessageStatus::Delivered {
                    arrived_at,
                    deadline_passed: true,
                },
                format!("Not shown by {shown}. The message stays readable in the inbox."),
            ),
        ] {
            let answer = MessageToolResult::Returned(MessageWriteStatus::Answered {
                message_id: "019a0000-0000-7000-8000-000000000003".parse().unwrap(),
                delivery: MessageDeliveryObservation::Detailed(MessageStatusDetail {
                    status,
                    wait: None,
                    cutoff: cutoff.parse().unwrap(),
                }),
            });
            let text = message_status_text(&answer);
            assert!(text.ends_with(&words), "{text}");
        }
    }
}

#[test]
fn status_text_names_the_unknown_session_refusal() {
    assert_delivery_refusal_text(
        MessageRefusal::UnknownSession,
        "Refused by the recipient's Mac: unknown session.",
    );
}

#[test]
fn status_text_names_the_ambiguous_session_refusal() {
    assert_delivery_refusal_text(
        MessageRefusal::AmbiguousSession,
        "Refused by the recipient's Mac: two sessions match.",
    );
}

fn assert_delivery_refusal_text(reason: MessageRefusal, words: &str) {
    let message_id: MessageId = "019a0000-0000-7000-8000-000000000003".parse().unwrap();
    let result = MessageToolResult::Returned(MessageWriteStatus::Answered {
        message_id: message_id.clone(),
        delivery: MessageDeliveryObservation::Checked(MessageStatus::Refused { reason }),
    });
    assert_eq!(
        message_status_text(&result),
        format!("Accepted by central. Message id {message_id}.\n{words}")
    );
}

fn direct_message(message_id: &str, body: &str) -> MessageRecord {
    let now = "2030-01-01T00:00:00Z".parse().unwrap();
    MessageRecord {
        message_id: message_id.parse().unwrap(),
        sender: workspace_model::central_mail::MessageSender::Central,
        target: workspace_ids::SessionRef {
            machine_id: "019f0000-0000-7000-8000-000000000032".parse().unwrap(),
            session_id: "reader".to_owned().try_into().unwrap(),
        },
        body: workspace_model::central_mail::MessageBody::Direct {
            body: body.to_owned().try_into().unwrap(),
            delivery: workspace_model::central_mail::MessageDelivery::Auto,
            reply_to: None,
        },
        state: workspace_model::central_mail::MessageState::Delivered,
        source: None,
        created_at: now,
        updated_at: now,
    }
}

#[test]
fn plain_inbox_text_prints_every_body_as_sent_including_the_last_ones_trailing_whitespace() {
    let page = MessageInboxPage {
        resolved_senders: Default::default(),
        messages: vec![
            direct_message("019f0000-0000-7000-8000-000000000041", "first  "),
            direct_message("019f0000-0000-7000-8000-000000000042", "last line\t\n"),
        ],
    };

    let text = message_inbox_text(&MessageToolResult::Returned(page));

    assert_eq!(
        text,
        "2030-01-01T00:00:00+00:00 · 019f0000-0000-7000-8000-000000000041\nfirst  \n\
         2030-01-01T00:00:00+00:00 · 019f0000-0000-7000-8000-000000000042\nlast line\t\n"
    );
    assert_eq!(
        message_inbox_text(&MessageToolResult::Returned(MessageInboxPage {
            resolved_senders: Default::default(),
            messages: vec![]
        })),
        "No current messages."
    );
}

#[test]
fn plain_inbox_text_prints_a_wake_id_and_full_body() {
    let mut wake = direct_message("019f0000-0000-7000-8000-000000000043", "unused");
    let body = "Wake text that must remain readable. ".repeat(5);
    wake.body = workspace_model::central_mail::MessageBody::Wake {
        wake_id: "019f0000-0000-7000-8000-000000000044".parse().unwrap(),
        text: body.clone().try_into().unwrap(),
        delivery: None,
        generation_guard: None,
    };
    let text = message_inbox_text(&MessageToolResult::Returned(MessageInboxPage {
        resolved_senders: Default::default(),
        messages: vec![wake],
    }));
    assert_eq!(
        text,
        format!(
            "2030-01-01T00:00:00+00:00 · 019f0000-0000-7000-8000-000000000043 · wake 019f0000-0000-7000-8000-000000000044\n{body}"
        )
    );
}

#[test]
fn inbox_exact_arguments_validate_id_exclusivity_and_both_link_identities() {
    let machine = "019f0000-0000-7000-8000-000000000032";
    let message = "019f0000-0000-7000-8000-000000000043";
    let link = format!("router://{machine}/push/{message}");
    let id: MessageId = message.parse().unwrap();
    assert_eq!(
        MessageInboxRead::from_selection(None, Some(id.clone()), None).unwrap(),
        MessageInboxRead::Exact {
            machine_id: None,
            message_id: id.clone()
        },
    );
    assert_eq!(
        MessageInboxRead::from_selection(None, None, Some(&link)).unwrap(),
        MessageInboxRead::Exact {
            machine_id: Some(machine.parse().unwrap()),
            message_id: id.clone()
        },
    );
    let version_four = "019f0000-0000-4000-8000-000000000032";
    let invalid_machine = format!("router://{version_four}/push/{message}");
    let invalid_message = format!("router://{machine}/push/{version_four}");
    for (limit, exact, link) in [
        (None, Some(id.clone()), Some(link.as_str())),
        (Some(10), Some(id), None),
        (Some(10), None, Some(link.as_str())),
        (None, None, Some(invalid_machine.as_str())),
        (None, None, Some(invalid_message.as_str())),
        (None, None, Some("router://bad/push/also-bad")),
    ] {
        assert_eq!(
            MessageInboxRead::from_selection(limit, exact, link),
            Err(MessageToolRefusal::InvalidArguments)
        );
    }
}

#[test]
fn address_text_prints_the_exact_pair_ready_to_paste_into_to() {
    // Arrange
    let arguments: MessageAddressArguments =
        serde_json::from_value(json!({"callerSessionId":"fixture-caller"})).unwrap();
    let address = MessageToolResult::Returned(MessageAddress {
        address: SessionRef {
            machine_id: "019f0000-0000-7000-8000-000000000032".parse().unwrap(),
            session_id: "fixture-caller".to_owned().try_into().unwrap(),
        },
    });

    // Act
    let text = message_address_text(&address);
    let encoded = serde_json::to_value(&address).unwrap();

    // Assert
    assert_eq!(
        arguments.caller_session_id.unwrap().as_str(),
        "fixture-caller"
    );
    assert!(
        serde_json::from_value::<MessageAddressArguments>(
            json!({"callerSessionId":"fixture-caller","machineId":"extra"})
        )
        .is_err()
    );
    assert_eq!(
        text,
        r#"{"machineId":"019f0000-0000-7000-8000-000000000032","sessionId":"fixture-caller"}"#
    );
    assert_eq!(
        encoded,
        json!({"kind":"returned","value":{"address":{"machineId":"019f0000-0000-7000-8000-000000000032","sessionId":"fixture-caller"}}})
    );
    let pasted: SessionRef = serde_json::from_str(&text).unwrap();
    assert_eq!(
        MessageToolResult::Returned(MessageAddress { address: pasted }),
        address
    );
}

#[test]
fn a_wrong_address_names_the_exact_to_shape_and_the_service_id_mistake() {
    // Arrange
    let invalid =
        MessageToolResult::<MessageSendOutcome>::Refused(MessageToolRefusal::InvalidAddress);
    let service_id = MessageToolResult::<MessageSendOutcome>::Refused(
        MessageToolRefusal::RouterServiceIdAddress,
    );

    // Act
    let invalid_text = message_send_text(&invalid);
    let service_id_text = message_send_text(&service_id);
    let service_id_wire = serde_json::to_value(&service_id).unwrap();

    // Assert
    assert_eq!(
        invalid_text,
        "Use --to '{\"machineId\":\"<enrolled machine id>\",\"sessionId\":\"<session id>\"}'. The recipient's `agent-collaboration whoami --json` prints it as dmAddress. A Router serviceId, an endpoint/session pair or a local SessionRef is not a message address."
    );
    assert_eq!(
        service_id_text,
        "This machineId is this Router's local serviceId, not a message address. Use the enrolled machine id: `agent-collaboration whoami --json` prints dmAddress."
    );
    assert_eq!(
        service_id_wire,
        json!({"kind":"refused","value":{"kind":"routerServiceIdAddress"}})
    );
    assert_eq!(
        serde_json::from_value::<MessageToolResult<MessageSendOutcome>>(service_id_wire).unwrap(),
        service_id
    );
}

#[test]
fn an_unadmitted_sender_is_told_to_admit_the_session_not_that_central_is_unavailable() {
    // Arrange
    let refused = MessageToolResult::<MessageSendOutcome>::Refused(MessageToolRefusal::Submission(
        MessageSubmitRefusal::SessionNotAdmitted,
    ));

    // Act
    let encoded = serde_json::to_value(&refused).unwrap();
    let text = message_send_text(&refused);

    // Assert
    assert_eq!(
        encoded,
        json!({"kind":"refused","value":{"kind":"submission","reason":"sessionNotAdmitted"}})
    );
    assert_eq!(
        text,
        "Session not admitted: this session is not registered with Central on this Mac. In this directly opened chat run `codex-router session admit --wait --json` (or `codex-router session default-workspace show --json` if workspace selection is ambiguous) and ask the Mac owner to approve the Switchboard card."
    );
}

#[test]
fn an_unknown_sender_is_told_to_check_session_identity_before_admission() {
    let refused = MessageToolResult::<MessageSendOutcome>::Refused(MessageToolRefusal::Caller(
        MessageCallerRefusal::UnknownSession,
    ));

    assert_eq!(
        message_send_text(&refused),
        "No session on this Mac matches the reported id. Check SWITCHBOARD_SESSION_ID or CODEX_THREAD_ID, CLAUDE_CODE_SESSION_ID, CURSOR_CONVERSATION_ID, ANTIGRAVITY_CONVERSATION_ID with `agent-collaboration whoami`. If this is a directly opened chat, run `codex-router session admit --wait --json` (or `codex-router session default-workspace show --json` if workspace selection is ambiguous)."
    );
}
#[test]
fn message_queue_refusals_have_distinct_json_and_text() {
    for (reason, code, words) in [
        (MessageSubmitRefusal::LinkBusy, "linkBusy", "queue is full"),
        (
            MessageSubmitRefusal::RunNotRegistered,
            "runNotRegistered",
            "has not registered",
        ),
        (
            MessageSubmitRefusal::SendWindowElapsed,
            "sendWindowElapsed",
            "send window expired",
        ),
    ] {
        let refused = MessageToolResult::<MessageSendOutcome>::Refused(
            MessageToolRefusal::Submission(reason),
        );
        assert_eq!(
            serde_json::to_value(&refused).unwrap(),
            json!({"kind":"refused","value":{"kind":"submission","reason":code}})
        );
        assert!(message_send_text(&refused).contains(words));
    }
}
