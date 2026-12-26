//! Check C.2: Fixed-seed Hegel generation over every `ToRouter` frame, every
//! Mac `CentralCallReply`, every production `MacCall`, and every downgrade
//! table row in every wire location where it can stand.

#[path = "mac_vocabulary_downgrade_samples_test.rs"]
mod downgrade_samples;
#[path = "mac_vocabulary_samples_test.rs"]
mod samples;

use std::collections::BTreeMap;

use hegel::{Hegel, Settings, TestCase, generators as gs};
use serde_json::Value;
use workspace_model::{
    WorkspaceAnswer, WorkspaceResult,
    central_mail::{
        CentralMailRefusal, CentralMailResult, MessageBody, MessageOutcome, MessageRefusal,
        MessageStatus,
    },
    s4a_wake_wire::{FirstFireResult, WakeAnswer, WakeErrorCode, WakeOperationStatus, WakeResult},
    s4b_schedule_wire::{MissedReason, ScheduleAnswer, ScheduleErrorCode, ScheduleResult},
};

use self::{
    downgrade_samples::downgrade_sample,
    samples::{SampleIds, baseline_sample},
};
use super::schema_tests::load_validator;
use crate::{
    CentralCallReply, DataFrame, DeliveryMessage, EgressReader, FrameDirection, LinkCallRefusal,
    LinkFrame, MacVocabulary, ReplyPayload, RequestRefusal, RequestStatusAnswer, TypedCallResult,
    decode_text, encode_central_egress, encode_text,
};

const TOTAL_VARIANTS: usize = 56;

fn sample_frame(case: &TestCase, variant: usize) -> (&'static str, LinkFrame) {
    let ids = SampleIds::draw(case);
    if variant < 40 {
        baseline_sample(&ids, variant)
    } else {
        downgrade_sample(&ids, variant)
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
                if matches!(result.as_ref(), TypedCallResult::Answered { reply: CentralCallReply::ScheduleCommand(envelope) } if matches!(&envelope.body.result, ScheduleResult::Answered(ScheduleAnswer::RunsListed { runs, .. }) if runs.len() == 1 && runs[0].missed_reason() == Some(MissedReason::SessionGone)))
        )),
        "downgrade:missed_reason_in_run_shown" => assert!(matches!(
            decoded,
            LinkFrame::Data(DataFrame::CentralCallReply { result, .. })
                if matches!(result.as_ref(), TypedCallResult::Answered { reply: CentralCallReply::ScheduleCommand(envelope) } if matches!(&envelope.body.result, ScheduleResult::Answered(ScheduleAnswer::RunShown { run, .. }) if run.missed_reason() == Some(MissedReason::SessionGone)))
        )),
        "reply:closeSession" | "reply:reopenSession" | "reply:listClosedMachineSessions" => {
            assert!(matches!(
                decoded,
                LinkFrame::Data(DataFrame::CentralCallReply { result, .. })
                    if matches!(result.as_ref(), TypedCallResult::Refused { reason: LinkCallRefusal::UnknownCall })
            ));
        }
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
        let chosen = case.draw(
            gs::integers::<usize>()
                .min_value(0)
                .max_value(TOTAL_VARIANTS - 1),
        );
        let (label, frame) = sample_frame(&case, chosen);
        *counts.borrow_mut().entry(label).or_insert(0) += 1;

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
            let (text, oversized) = encode_central_egress(&frame, reader).unwrap().into_parts();
            assert_eq!(oversized, None, "unexpected oversized fallback for {label}");
            if text != "pong" {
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
    })
    .settings(Settings::new().test_cases(600).seed(Some(225)))
    .run();

    let counts = counts.into_inner();
    assert_eq!(
        counts.len(),
        TOTAL_VARIANTS,
        "every frame, reply, call, and downgrade location must be reached"
    );
    for (label, count) in &counts {
        assert!(*count > 0, "zero coverage for {label}");
    }
}
