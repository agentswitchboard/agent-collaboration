//! Check C.2: Fixed-seed Hegel generation over every `ToRouter` frame, every
//! Mac `CentralCallReply`, every production `MacCall`, and every downgrade
//! table row in every wire location where it can stand, plus schema-diff
//! completeness and fixed-number downgrade step proofs.

#[path = "mac_vocabulary_downgrade_samples_test.rs"]
mod downgrade_samples;
#[path = "mac_vocabulary_harness_account_samples_test.rs"]
mod harness_account_samples;
#[path = "mac_vocabulary_samples_test.rs"]
mod samples;
#[path = "mac_vocabulary_schema_diff_test.rs"]
mod schema_diff;

use std::collections::BTreeMap;

use fleet_rpc::Envelope;
use hegel::{Hegel, Settings};
use serde_json::{Value, json};
use workspace_model::{
    WorkspaceAnswer, WorkspaceResult,
    central_mail::{
        CentralMailRefusal, CentralMailResult, MessageBody, MessageOutcome, MessageRefusal,
        MessageStatus,
    },
    s4a_wake_wire::{
        FirstFireResult, WakeAnswer, WakeCommandReply, WakeErrorCode, WakeOperationError,
        WakeOperationStatus, WakeRequestSubject, WakeResult,
    },
    s4b_schedule_wire::{MissedReason, ScheduleAnswer, ScheduleErrorCode, ScheduleResult},
};

use self::{
    downgrade_samples::downgrade_sample,
    harness_account_samples::harness_account_sample,
    samples::{SampleIds, baseline_sample},
};
use super::{
    downgrade::adapt_link_frame_for_number,
    schema_tests::{load_schema, load_validator},
};
use crate::{
    CentralCallReply, CorrelationId, DataFrame, DeliveryMessage, EgressReader, FrameDirection,
    LinkFrame, MacCallSkip, MacVocabulary, ReplyPayload, RequestRefusal, RequestStatusAnswer,
    SocketMacCallState, TypedCallResult, decode_text, encode_central_egress, encode_text,
};

#[path = "mac_vocabulary_v3_downgrade_test.rs"]
mod v3_samples;
use v3_samples::NEVER_SENT_BELOW_VOCABULARY;
const FIRST_V3_VARIANT: usize = 59;
const FIRST_V5_DOWNGRADE_VARIANT: usize = 77;
const FIRST_V6_VARIANT: usize = 87;
const TOTAL_VARIANTS: usize = FIRST_V6_VARIANT + 10;
const FIRST_DOWNGRADE_VARIANT: usize = 40;
const FIRST_V2_DOWNGRADE_VARIANT: usize = 56;
const FIRST_V4_DOWNGRADE_VARIANT: usize = 74;

/// Call replies introduced in a newer vocabulary are never replaced with a
/// refusal: an answer goes only to the Mac that made the call (for instance
/// `v0.1.257` sends no vocabulary header, so Central treats it as `0`, yet it
/// calls close, reopen, and list closed sessions and reads their answers).
/// Each exception is listed here with its call name and reason; any answer not
/// on this list must still validate against every older stored schema.
struct CallReplySchemaException {
    sample_label: &'static str,
    call_name: &'static str,
    introduced_in: u16,
    reason: &'static str,
}

const CALL_REPLY_SCHEMA_EXCEPTIONS: &[CallReplySchemaException] = &[
    CallReplySchemaException {
        sample_label: "reply:listWorkspaceSessions",
        call_name: "listWorkspaceSessions",
        introduced_in: 3,
        reason: "pre-V3 Macs cannot issue this call",
    },
    CallReplySchemaException {
        sample_label: "reply:controlRemoteSession",
        call_name: "controlRemoteSession",
        introduced_in: 3,
        reason: "pre-V3 Macs cannot issue this call",
    },
    CallReplySchemaException {
        sample_label: "reply:readMachineSessionControlState",
        call_name: "readMachineSessionControlState",
        introduced_in: 3,
        reason: "pre-V3 Macs cannot issue this call",
    },
    CallReplySchemaException {
        sample_label: "reply:stageRemotePromptPart",
        call_name: "stageRemotePromptPart",
        introduced_in: 3,
        reason: "pre-V3 Macs cannot issue this call",
    },
    CallReplySchemaException {
        sample_label: "reply:promptRemoteSession",
        call_name: "promptRemoteSession",
        introduced_in: 3,
        reason: "pre-V3 Macs cannot issue this call",
    },
    CallReplySchemaException {
        sample_label: "reply:readRemotePromptPart",
        call_name: "readRemotePromptPart",
        introduced_in: 3,
        reason: "pre-V3 Macs cannot issue this call",
    },
    CallReplySchemaException {
        sample_label: "reply:reportRemotePromptOutcome",
        call_name: "reportRemotePromptOutcome",
        introduced_in: 3,
        reason: "pre-V3 Macs cannot issue this call",
    },
    CallReplySchemaException {
        sample_label: "reply:closeSession",
        call_name: "closeSession",
        introduced_in: 1,
        reason: "0.1.256 never makes this call",
    },
    CallReplySchemaException {
        sample_label: "reply:reopenSession",
        call_name: "reopenSession",
        introduced_in: 1,
        reason: "0.1.256 never makes this call",
    },
    CallReplySchemaException {
        sample_label: "reply:listClosedMachineSessions",
        call_name: "listClosedMachineSessions",
        introduced_in: 1,
        reason: "0.1.256 never makes this call",
    },
    CallReplySchemaException {
        sample_label: "reply:registerMachineHandoffKey",
        call_name: "registerMachineHandoffKey",
        introduced_in: 6,
        reason: "no Mac below vocabulary 6 makes this call",
    },
    CallReplySchemaException {
        sample_label: "reply:publishMachineHarnessSnapshot",
        call_name: "publishMachineHarnessSnapshot",
        introduced_in: 6,
        reason: "no Mac below vocabulary 6 makes this call",
    },
    CallReplySchemaException {
        sample_label: "reply:reportMachineOnboardingChallenge",
        call_name: "reportMachineOnboardingChallenge",
        introduced_in: 6,
        reason: "no Mac below vocabulary 6 makes this call",
    },
    CallReplySchemaException {
        sample_label: "reply:settleMachineOnboardingCeremony",
        call_name: "settleMachineOnboardingCeremony",
        introduced_in: 6,
        reason: "no Mac below vocabulary 6 makes this call",
    },
    CallReplySchemaException {
        sample_label: "reply:reportWorkspaceExtensionProjection",
        call_name: "reportWorkspaceExtensionProjection",
        introduced_in: 6,
        reason: "no Mac below vocabulary 6 makes this call",
    },
];

/// Calls to a Mac that have no older form. An older Mac never gets one: `SocketMacCallState`
/// lets a call through only when the Mac announced its kind, and an older Mac cannot name it.
const ANNOUNCED_CALLS_OF_VOCABULARY_6: &[&str] = &[
    "call:applyMachineProfilePolicy",
    "call:beginMachineOnboarding",
    "call:submitMachineOnboardingEnvelope",
    "call:cancelMachineOnboarding",
    "call:syncWorkspaceExtensions",
];

fn is_unannounced_call(label: &str, number: u16) -> bool {
    number < 6 && ANNOUNCED_CALLS_OF_VOCABULARY_6.contains(&label)
}

fn call_reply_exception(label: &str, number: u16) -> Option<&'static CallReplySchemaException> {
    CALL_REPLY_SCHEMA_EXCEPTIONS
        .iter()
        .find(|entry| entry.sample_label == label && number < entry.introduced_in)
}

fn sample_frame_with_ids(ids: &SampleIds, variant: usize) -> (&'static str, LinkFrame) {
    if (FIRST_V3_VARIANT..FIRST_V4_DOWNGRADE_VARIANT).contains(&variant) {
        v3_samples::sample(ids, variant)
    } else if variant < FIRST_DOWNGRADE_VARIANT {
        baseline_sample(ids, variant)
    } else if variant < FIRST_V6_VARIANT {
        downgrade_sample(ids, variant)
    } else {
        harness_account_sample(ids, variant)
    }
}

fn assert_expected_v0_translation(label: &str, decoded: &LinkFrame) {
    match label {
        "downgrade:mail_refusal_in_reply" => assert!(matches!(
            decoded,
            LinkFrame::Data(DataFrame::Reply { result, .. })
                if matches!(result.as_ref(), ReplyPayload::Mail(CentralMailResult::Refused(CentralMailRefusal::UnknownSession { .. })))
        )),
        "downgrade:mail_refusal_in_request_status_refused" => assert!(matches!(
            decoded,
            LinkFrame::Data(DataFrame::RequestStatusReply { result, .. })
                if matches!(result.as_ref(), RequestStatusAnswer::Refused(RequestRefusal::Mail(CentralMailRefusal::UnknownSession { .. })))
        )),
        "downgrade:mail_refusal_in_request_status_answered" => assert!(matches!(
            decoded,
            LinkFrame::Data(DataFrame::RequestStatusReply { result, .. })
                if matches!(result.as_ref(), RequestStatusAnswer::Answered(ReplyPayload::Mail(CentralMailResult::Refused(CentralMailRefusal::UnknownSession { .. }))))
        )),
        "downgrade:message_refusal_in_delivery_outcome" => assert!(matches!(
            decoded,
            LinkFrame::Data(DataFrame::Deliver { message, .. })
                if matches!(message.as_ref(), DeliveryMessage::System(record) if matches!(record.body, MessageBody::DeliveryOutcome { outcome: MessageOutcome::Refused { reason: MessageRefusal::UnknownSession }, .. }))
        )),
        "downgrade:message_refusal_in_message_status_reply" => assert!(matches!(
            decoded,
            LinkFrame::Data(DataFrame::Reply { result, .. })
                if matches!(result.as_ref(), ReplyPayload::Workspace(reply) if matches!(reply.result, WorkspaceResult::Done(WorkspaceAnswer::MessageStatus { status: MessageStatus::Refused { reason: MessageRefusal::UnknownSession } })))
        )),
        "downgrade:message_refusal_in_request_status_message_status" => assert!(matches!(
            decoded,
            LinkFrame::Data(DataFrame::RequestStatusReply { result, .. })
                if matches!(result.as_ref(), RequestStatusAnswer::Answered(ReplyPayload::Workspace(reply)) if matches!(reply.result, WorkspaceResult::Done(WorkspaceAnswer::MessageStatus { status: MessageStatus::Refused { reason: MessageRefusal::UnknownSession } })))
        )),
        "downgrade:message_refusal_in_message_status_detail" => assert!(matches!(
            decoded,
            LinkFrame::Data(DataFrame::CentralCallReply { result, .. })
                if matches!(result.as_ref(), TypedCallResult::Answered { reply: CentralCallReply::MessageStatusDetail(envelope) } if envelope.body.detail.is_some_and(|detail| detail.status == MessageStatus::Refused { reason: MessageRefusal::UnknownSession }))
        )),
        "downgrade:wake_error_in_wake_command_failed" => assert!(matches!(
            decoded,
            LinkFrame::Data(DataFrame::CentralCallReply { result, .. })
                if matches!(result.as_ref(), TypedCallResult::Answered { reply: CentralCallReply::WakeCommand(envelope) } if matches!(&envelope.body.result, WakeResult::Failed(error) if error.code == WakeErrorCode::RecipientSessionMissing))
        )),
        "downgrade:wake_error_in_wake_operation_shown" => assert!(matches!(
            decoded,
            LinkFrame::Data(DataFrame::CentralCallReply { result, .. })
                if matches!(result.as_ref(), TypedCallResult::Answered { reply: CentralCallReply::WakeCommand(envelope) } if matches!(&envelope.body.result, WakeResult::Answered(WakeAnswer::OperationShown { status: WakeOperationStatus::Failed { error }, .. }) if error.code == WakeErrorCode::RecipientSessionMissing))
        )),
        "downgrade:wake_error_in_wait_wake_first_fire" => assert!(matches!(
            decoded,
            LinkFrame::Data(DataFrame::CentralCallReply { result, .. })
                if matches!(result.as_ref(), TypedCallResult::Answered { reply: CentralCallReply::WaitWakeFirstFire(envelope) } if matches!(&envelope.body.result, FirstFireResult::Failed(error) if error.code == WakeErrorCode::RecipientSessionMissing))
        )),
        "downgrade:schedule_error_in_schedule_command_failed" => assert!(matches!(
            decoded,
            LinkFrame::Data(DataFrame::CentralCallReply { result, .. })
                if matches!(result.as_ref(), TypedCallResult::Answered { reply: CentralCallReply::ScheduleCommand(envelope) } if matches!(&envelope.body.result, ScheduleResult::Failed(error) if error.code == ScheduleErrorCode::InvalidField))
        )),
        "downgrade:missed_reason_in_runs_listed" => assert!(matches!(
            decoded,
            LinkFrame::Data(DataFrame::CentralCallReply { result, .. })
                if matches!(result.as_ref(), TypedCallResult::Answered { reply: CentralCallReply::ScheduleCommand(envelope) } if matches!(&envelope.body.result, ScheduleResult::Answered(ScheduleAnswer::RunsListed { runs, .. }) if matches!(runs.as_slice(), [run] if run.missed_reason() == Some(MissedReason::SessionGone))))
        )),
        "downgrade:missed_reason_in_run_shown" => assert!(matches!(
            decoded,
            LinkFrame::Data(DataFrame::CentralCallReply { result, .. })
                if matches!(result.as_ref(), TypedCallResult::Answered { reply: CentralCallReply::ScheduleCommand(envelope) } if matches!(&envelope.body.result, ScheduleResult::Answered(ScheduleAnswer::RunShown { run, .. }) if run.missed_reason() == Some(MissedReason::SessionGone)))
        )),
        "reply:closeSession" => assert!(matches!(
            decoded,
            LinkFrame::Data(DataFrame::CentralCallReply { result, .. })
                if matches!(result.as_ref(), TypedCallResult::Answered { reply: CentralCallReply::CloseSession(_) })
        )),
        "reply:reopenSession" => assert!(matches!(
            decoded,
            LinkFrame::Data(DataFrame::CentralCallReply { result, .. })
                if matches!(result.as_ref(), TypedCallResult::Answered { reply: CentralCallReply::ReopenSession(_) })
        )),
        "reply:listClosedMachineSessions" => assert!(matches!(
            decoded,
            LinkFrame::Data(DataFrame::CentralCallReply { result, .. })
                if matches!(result.as_ref(), TypedCallResult::Answered { reply: CentralCallReply::ListClosedMachineSessions(_) })
        )),
        "downgrade:v2_tool_request_waiting" | "downgrade:v2_tool_request_ended_giver" => {
            assert!(matches!(
                decoded,
                LinkFrame::Data(DataFrame::CentralCallReply { result, .. })
                    if matches!(
                        result.as_ref(),
                        TypedCallResult::Answered {
                            reply: CentralCallReply::ReadApprovalForSession(envelope)
                        } if matches!(
                            &envelope.body,
                            approval_request_protocol::ReadApprovalForSessionReply::Request { view }
                                if view.provider_approval_offer().is_some_and(|offer| {
                                    offer.description().map(|d| d.as_str())
                                        == Some(approval_request_protocol::OLDER_MAC_NOTICE)
                                })
                        )
                    )
            ));
        }
        "downgrade:v2_question_oversized" => {
            assert!(matches!(
                decoded,
                LinkFrame::Data(DataFrame::CentralCallReply { result, .. })
                    if matches!(
                        result.as_ref(),
                        TypedCallResult::Answered {
                            reply: CentralCallReply::ReadApprovalForSession(envelope)
                        } if matches!(
                            &envelope.body,
                            approval_request_protocol::ReadApprovalForSessionReply::Request { view }
                                if view.provider_question_offer().is_some_and(|offer| {
                                    offer.prompt().as_str()
                                        == approval_request_protocol::OLDER_MAC_NOTICE
                                })
                        )
                    )
            ));
        }
        "downgrade:v4_still_waiting_undelivered" => assert!(matches!(
            decoded,
            LinkFrame::Data(DataFrame::Deliver { message, .. })
                if matches!(message.as_ref(), DeliveryMessage::System(record) if matches!(record.body, MessageBody::DeliveryOutcome { outcome: MessageOutcome::DeliveryNotConfirmed, .. }))
        )),
        "downgrade:v4_still_waiting_delivered" => assert!(matches!(
            decoded,
            LinkFrame::Data(DataFrame::Deliver { message, .. })
                if matches!(message.as_ref(), DeliveryMessage::System(record) if matches!(record.body, MessageBody::DeliveryOutcome { outcome: MessageOutcome::DeliveredSeenNotConfirmed { .. }, .. }))
        )),
        "downgrade:v4_seven_days_left" => assert!(matches!(
            decoded,
            LinkFrame::Data(DataFrame::Deliver { message, time_left: Some(time_left), .. })
                if matches!(message.as_ref(), DeliveryMessage::Direct(_)) && u32::from(*time_left) == 900_000
        )),
        _ => {}
    }
}

#[test]
fn hegel_downgraded_frames_validate_against_every_older_vocabulary_and_decode_text() {
    let validators: Vec<(u16, jsonschema::Validator)> = (0..=MacVocabulary::CURRENT.number())
        .map(|number| (number, load_validator(number)))
        .collect();
    let counts = std::cell::RefCell::new(BTreeMap::<&'static str, usize>::new());

    Hegel::new(|case| {
        let ids = SampleIds::draw(&case);
        for variant in 0..TOTAL_VARIANTS {
        let (label, frame) = sample_frame_with_ids(&ids, variant);


        let raw_original = encode_text(&frame, FrameDirection::ToRouter).unwrap();
        let (person_text, person_oversized) = encode_central_egress(&frame, EgressReader::Person)
            .unwrap()
            .into_parts();
        assert_eq!(person_oversized, None);
        assert_eq!(
            person_text, raw_original,
            "EgressReader::Person must never rewrite frames ({label})"
        );

        for (number, validator) in &validators {
            let reader = EgressReader::Mac(MacVocabulary::new(*number));
            let encoded = encode_central_egress(&frame, reader);
            if *number < 3 && NEVER_SENT_BELOW_VOCABULARY.contains(&label) {
                assert!(matches!(encoded, Err(crate::ProtocolError::VocabularyTooOld { required: 3, reader }) if reader == *number), "{label} reached an old Mac");
                continue;
            }
            let (text, oversized) = encoded.unwrap().into_parts();
            if *number < 3 && label == "downgrade:update" {
                let value: Value = serde_json::from_str(&text).unwrap();
                assert_eq!(value["result"]["reply"]["envelope"]["body"]["reason"],json!({"kind":"executionFailed","message":"update the Router on target"}));
            }
            assert_eq!(oversized, None, "unexpected oversized fallback for {label}");
            if let Some(exception) = call_reply_exception(label, *number) {
                assert!(!exception.reason.is_empty());
                assert_eq!(
                    text, raw_original,
                    "call reply `{label}` ({}) must come out unchanged for MacVocabulary({number})",
                    exception.reason
                );
                let value: Value = serde_json::from_str(&text).unwrap();
                assert_eq!(
                    value["result"]["reply"]["call"].as_str(),
                    Some(exception.call_name),
                    "named exception `{label}` must match its call name"
                );
            } else if is_unannounced_call(label, *number) {
                let LinkFrame::Data(DataFrame::CallMac { request, .. }) = &frame else {
                    panic!("`{label}` is a call to a Mac");
                };
                assert_eq!(
                    SocketMacCallState::default().check_request(request),
                    Err(MacCallSkip::KindNotAdvertised),
                    "`{label}` must not go to a Mac that did not announce it"
                );
            } else if text != "pong" {

                let value: Value = serde_json::from_str(&text).unwrap();
                if let Err(error) = validator.validate(&value) {
                    panic!(
                        "frame `{label}` downgraded for MacVocabulary({number}) failed stored schema: {error}\nwire: {text}"
                    );
                }
            }
            let decoded = decode_text(&text, FrameDirection::ToRouter).unwrap_or_else(|error| {
                panic!(
                    "frame `{label}` downgraded for MacVocabulary({number}) failed decode_text: {error}\nwire: {text}"
                )
            });
            if *number == 0 {
                assert_expected_v0_translation(label, &decoded);
            } else if *number == MacVocabulary::CURRENT.number() {
                assert_eq!(
                    text, raw_original,
                    "current vocabulary must keep {label} intact"
                );
            }
        }
        *counts.borrow_mut().entry(label).or_insert(0) += 1;
        }
    })
    .settings(Settings::new().test_cases(800).seed(Some(225)))
    .run();

    let counts = counts.into_inner();
    assert_eq!(
        counts.len(),
        TOTAL_VARIANTS,
        "every frame, reply, call, and downgrade location must be reached"
    );
    for (label, count) in &counts {
        eprintln!("{label}: {count} generated");
        assert!(*count > 0, "zero coverage for {label}");
    }
}

#[test]
fn downgrade_step_below_one_keeps_every_v1_word_and_answer_for_explicit_number_one() {
    let ids = SampleIds::fixed();
    for variant in FIRST_DOWNGRADE_VARIANT..FIRST_V2_DOWNGRADE_VARIANT {
        let (label, frame) = sample_frame_with_ids(&ids, variant);
        assert_eq!(
            adapt_link_frame_for_number(&frame, 1),
            None,
            "explicit vocabulary 1 must keep `{label}` untouched even if CURRENT rises"
        );
        if call_reply_exception(label, 0).is_some() {
            assert_eq!(
                adapt_link_frame_for_number(&frame, 0),
                None,
                "call reply `{label}` must stay unchanged even for explicit vocabulary 0"
            );
        } else {
            let downgraded = adapt_link_frame_for_number(&frame, 0)
                .unwrap_or_else(|| panic!("explicit vocabulary 0 must downgrade `{label}`"));
            assert_expected_v0_translation(label, &downgraded);
        }
    }
}

#[test]
fn downgrade_step_below_two_keeps_every_v2_offer_for_two_and_adapts_zero_and_one() {
    let ids = SampleIds::fixed();
    for variant in FIRST_V2_DOWNGRADE_VARIANT..FIRST_V3_VARIANT {
        let (label, frame) = sample_frame_with_ids(&ids, variant);
        assert_eq!(
            adapt_link_frame_for_number(&frame, 2),
            None,
            "explicit vocabulary 2 must keep `{label}` untouched"
        );
        for older in [0u16, 1u16] {
            let downgraded = adapt_link_frame_for_number(&frame, older)
                .unwrap_or_else(|| panic!("vocabulary {older} must downgrade `{label}`"));
            assert_expected_v0_translation(label, &downgraded);
        }
    }
}

#[test]
fn every_mac_below_the_still_waiting_vocabulary_gets_fifteen_minutes_and_an_older_word() {
    let ids = SampleIds::fixed();
    for variant in FIRST_V4_DOWNGRADE_VARIANT..FIRST_V5_DOWNGRADE_VARIANT {
        let (label, frame) = sample_frame_with_ids(&ids, variant);
        assert_eq!(
            adapt_link_frame_for_number(&frame, 4),
            None,
            "explicit vocabulary 4 must keep `{label}` untouched"
        );
        for older in 0..4 {
            let downgraded = adapt_link_frame_for_number(&frame, older)
                .unwrap_or_else(|| panic!("vocabulary {older} must downgrade `{label}`"));
            assert_expected_v0_translation(label, &downgraded);
        }
    }
}

#[test]
fn downgrade_step_below_one_translates_nested_applied_wake_operation_failure() {
    let ids = SampleIds::fixed();
    let correlation_id: CorrelationId = ids.id.parse().unwrap();
    let org = serde_json::from_value(json!(ids.org)).unwrap();
    let outer_op = serde_json::from_value(json!(ids.other)).unwrap();
    let inner_op = serde_json::from_value(json!(ids.id)).unwrap();
    let subject: WakeRequestSubject = serde_json::from_value(json!({
        "kind": "operationShow",
        "operationId": ids.other,
        "wakeId": null,
        "deliveryId": null,
        "listFilter": null,
        "page": null
    }))
    .unwrap();
    let error: WakeOperationError = serde_json::from_value(json!({
        "code": "recipientSessionClosed",
        "stage": "admission",
        "class": { "kind": "invalidRequest", "field": "target" },
        "wakeId": null,
        "deliveryId": null,
        "operationId": ids.id,
        "whatChanged": "nothing",
        "nextAction": "fixRequest"
    }))
    .unwrap();
    // Constructed directly as Rust types because WakeAnswer::OperationShown's
    // recorded_operation_id() is None (so WakeCommandReply::Deserialize rejects
    // nested OperationShown inside Applied); this proves the defensive
    // Applied { answer } downgrade branch works if it is ever reached.
    let frame = LinkFrame::Data(DataFrame::CentralCallReply {
        correlation_id,
        result: Box::new(TypedCallResult::Answered {
            reply: CentralCallReply::WakeCommand(Envelope {
                target: org,
                body: WakeCommandReply {
                    subject,
                    result: WakeResult::Answered(WakeAnswer::OperationShown {
                        operation_id: outer_op,
                        status: WakeOperationStatus::Applied {
                            answer: Box::new(WakeAnswer::OperationShown {
                                operation_id: inner_op,
                                status: WakeOperationStatus::Failed {
                                    error: Box::new(error),
                                },
                            }),
                        },
                    }),
                },
            }),
        }),
    });

    assert_eq!(adapt_link_frame_for_number(&frame, 1), None);
    let downgraded = adapt_link_frame_for_number(&frame, 0)
        .expect("v0 must translate nested Applied { answer } failure");
    assert!(matches!(
        &downgraded,
        LinkFrame::Data(DataFrame::CentralCallReply { result, .. })
            if matches!(
                result.as_ref(),
                TypedCallResult::Answered { reply: CentralCallReply::WakeCommand(envelope) }
                    if matches!(
                        &envelope.body.result,
                        WakeResult::Answered(WakeAnswer::OperationShown {
                            status: WakeOperationStatus::Applied { answer },
                            ..
                        }) if matches!(
                            answer.as_ref(),
                            WakeAnswer::OperationShown {
                                status: WakeOperationStatus::Failed { error },
                                ..
                            } if error.code == WakeErrorCode::RecipientSessionMissing
                        )
                    )
            )
    ));

    let (text, oversized) = encode_central_egress(&frame, EgressReader::Mac(MacVocabulary::V0))
        .unwrap()
        .into_parts();
    assert_eq!(oversized, None);
    let wire: Value = serde_json::from_str(&text).unwrap();
    let v0_validator = load_validator(0);
    if let Err(err) = v0_validator.validate(&wire) {
        panic!("nested Applied downgrade failed mac-vocabulary-0.json: {err}\nwire: {text}");
    }
}

#[test]
fn stored_schema_diffs_are_covered_by_samples() {
    let ids = SampleIds::fixed();
    let sample_values: Vec<(&'static str, Value)> = (0..TOTAL_VARIANTS)
        .filter_map(|variant| {
            let (label, frame) = sample_frame_with_ids(&ids, variant);
            let text = encode_text(&frame, FrameDirection::ToRouter).unwrap();
            if text == "pong" {
                return None;
            }
            let value: Value = serde_json::from_str(&text).unwrap();
            Some((label, value))
        })
        .collect();

    for number in 1..=MacVocabulary::CURRENT.number() {
        let prev = load_schema(number - 1);
        let curr = load_schema(number);
        let added = schema_diff::diff_added_entries(&prev, &curr);
        if number == 1 {
            let expected: Vec<String> = vec![
                "CentralMailRefusal:const:recipientSessionClosed".to_owned(),
                "MacCentralCallReply:const:closeSession".to_owned(),
                "MacCentralCallReply:const:listClosedMachineSessions".to_owned(),
                "MacCentralCallReply:const:reopenSession".to_owned(),
                "MessageRefusal:enum:sessionClosed".to_owned(),
                "MissedReason:enum:sessionClosed".to_owned(),
                "ScheduleErrorCode:enum:recipientSessionClosed".to_owned(),
                "WakeErrorCode:enum:recipientSessionClosed".to_owned(),
            ];
            let actual: Vec<String> = added.iter().map(schema_diff::AddedEntry::label).collect();
            assert_eq!(
                actual, expected,
                "schema diff (0 -> 1) must find exactly the five words and three answers"
            );
        }
        if number == 6 {
            let expected: Vec<String> = vec![
                "MacCentralCallReply:const:publishMachineHarnessSnapshot".to_owned(),
                "MacCentralCallReply:const:registerMachineHandoffKey".to_owned(),
                "MacCentralCallReply:const:reportMachineOnboardingChallenge".to_owned(),
                "MacCentralCallReply:const:reportWorkspaceExtensionProjection".to_owned(),
                "MacCentralCallReply:const:settleMachineOnboardingCeremony".to_owned(),
                "MacProductionCall:const:applyMachineProfilePolicy".to_owned(),
                "MacProductionCall:const:beginMachineOnboarding".to_owned(),
                "MacProductionCall:const:cancelMachineOnboarding".to_owned(),
                "MacProductionCall:const:submitMachineOnboardingEnvelope".to_owned(),
                "MacProductionCall:const:syncWorkspaceExtensions".to_owned(),
            ];
            let actual: Vec<String> = added.iter().map(schema_diff::AddedEntry::label).collect();
            assert_eq!(
                actual, expected,
                "schema diff (5 -> 6) must find exactly the ten harness account calls"
            );
        }

        let mut missing = Vec::new();
        for entry in &added {
            let pruned = schema_diff::prune_entry(&curr, entry);
            let validator = jsonschema::validator_for(&pruned).unwrap_or_else(|error| {
                panic!(
                    "failed to compile pruned schema for {}: {error}",
                    entry.label()
                )
            });
            let covered = sample_values
                .iter()
                .any(|(_, value)| !validator.is_valid(value));
            if !covered {
                missing.push(entry.label());
            }
        }
        assert!(
            missing.is_empty(),
            "schema {number} added entries with no covering sample in mac_vocabulary_downgrade_samples_test.rs: {missing:?}"
        );
    }
}

#[test]
fn v5_reasons_are_preserved_only_for_readers_that_understand_them() {
    let ids = SampleIds::fixed();
    for variant in FIRST_V5_DOWNGRADE_VARIANT..FIRST_V6_VARIANT {
        let (label, frame) = sample_frame_with_ids(&ids, variant);
        assert_eq!(adapt_link_frame_for_number(&frame, 5), None, "{label}");
        let older = adapt_link_frame_for_number(&frame, 4).unwrap();
        let wire = encode_text(&older, FrameDirection::ToRouter).unwrap();
        assert!(!wire.contains("failureReason") && !wire.contains("internalFault"));
        if variant < 79 {
            assert!(wire.contains("sessionBusy"));
        }
    }
}
