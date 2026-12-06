#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! The notice prompts carry request ids and tool names only; the batched prompt tells the
//! parent to follow `Page.next` until null and says when more arrived than it lists; and each
//! submission ending maps to the queue's settlement the program design names (busy race kept,
//! a busy run's own no-effect refusal included; definite, uncertain and terminal cleared).

use collaboration_protocol::{
    ConversationOperationFailure, ConversationOperationFailureKind,
    ConversationOperationFailureStage, NonEmptyText, ProviderOperationEffect,
};
use provider_session_machines::{
    approval_notice_queue::BusyNotices,
    session_owner::{
        RevokeReason, SessionOwnerRefusal, SessionOwnerRejection, SettingEffectInProgress,
    },
};

use super::super::super::provider_owner_operations::owner_failure;
use super::{
    DrainSettlement, InputAcceptance, ObservedRunSubmissionError, batched_notice_prompt,
    drain_settlement, single_notice_prompt,
};
use crate::session_owner_door::OwnerDoorError;

const FIRST: &str = "019f0000-0000-7000-8000-000000000001";

fn id(index: u32) -> switchboard_message_system::approval_notice_driver::ApprovalRequestId {
    format!("019f0000-0000-7000-8000-{index:012x}")
        .parse()
        .unwrap()
}

#[test]
fn the_idle_prompt_names_only_the_request_and_the_tools() {
    let prompt = single_notice_prompt(&FIRST.parse().unwrap());

    assert!(prompt.contains(FIRST));
    for tool in ["approval_read", "approval_decide", "approval_pass_on"] {
        assert!(prompt.contains(tool), "{prompt}");
    }
}

#[test]
fn the_batched_prompt_lists_its_ids_and_says_to_page_until_next_is_null() {
    // Arrange: 105 distinct notices for one busy run.
    let mut notices = BusyNotices::<&str, u8, _>::default();
    for index in 1..=105 {
        let _ = notices.retain(&"parent", 1, id(index));
    }
    let batch = notices.take(&"parent", 1).unwrap();

    // Act
    let prompt = batched_notice_prompt(&batch);

    // Assert
    assert!(prompt.contains(&id(1).to_string()));
    assert!(prompt.contains(&id(64).to_string()));
    assert!(
        !prompt.contains(&id(65).to_string()),
        "only the first 64 are listed"
    );
    assert!(prompt.contains("More arrived"));
    assert!(prompt.contains("approval_list"));
    assert!(prompt.contains("Page.next until it is null"));
}

#[test]
fn each_submission_ending_maps_to_its_drain_settlement() {
    assert_eq!(
        drain_settlement(Ok(&InputAcceptance::Started)),
        DrainSettlement::Accepted
    );
    assert_eq!(
        drain_settlement(Ok(&InputAcceptance::ProviderStarted)),
        DrainSettlement::Accepted
    );
    assert_eq!(
        drain_settlement(Ok(&InputAcceptance::Unsent { reason: None })),
        DrainSettlement::BusyRace,
        "the run was not idle at submission"
    );
    assert_eq!(
        drain_settlement(Ok(&InputAcceptance::QueuePlanChanged)),
        DrainSettlement::BusyRace
    );
    assert_eq!(
        drain_settlement(Ok(&InputAcceptance::Unsent {
            reason: Some(RevokeReason::NotLoaded)
        })),
        DrainSettlement::Terminal
    );
    assert_eq!(
        drain_settlement(Ok(&InputAcceptance::Unknown)),
        DrainSettlement::Uncertain
    );
    assert_eq!(
        drain_settlement(Ok(&InputAcceptance::Queued)),
        DrainSettlement::Uncertain
    );
    let validation = ConversationOperationFailureStage::Validation;
    assert_eq!(
        drain_settlement(Err(&other(
            ConversationOperationFailureKind::Busy,
            validation,
            ProviderOperationEffect::None
        ))),
        DrainSettlement::BusyRace,
        "an earlier send still in flight took nothing: the batch waits for the next idle boundary"
    );
    assert_eq!(
        drain_settlement(Err(&other(
            ConversationOperationFailureKind::Busy,
            ConversationOperationFailureStage::Admission,
            ProviderOperationEffect::None
        ))),
        DrainSettlement::Definite,
        "an admission that ran out of time says nothing about the run being busy"
    );
    assert_eq!(
        drain_settlement(Err(&other(
            ConversationOperationFailureKind::Overloaded,
            validation,
            ProviderOperationEffect::None
        ))),
        DrainSettlement::Definite
    );
    assert_eq!(
        drain_settlement(Err(&other(
            ConversationOperationFailureKind::Busy,
            validation,
            ProviderOperationEffect::Unknown
        ))),
        DrainSettlement::Uncertain,
        "a refusal that may have taken effect is never handed back"
    );
}

#[test]
fn a_live_owner_busy_with_its_own_work_hands_the_batch_back() {
    // Arrange: the real owner refusal and its real public failure, which reads as an
    // admission-stage `Busy` with no effect.
    let public = owner_failure(
        collaboration_protocol::OperationId::try_from(
            "019a0000-0000-7000-8000-00000000d192".to_owned(),
        )
        .unwrap(),
        serde_json::from_value(serde_json::json!({
            "endpoint": {
                "serviceId": "019c0000-0000-7000-8000-00000000a101",
                "endpointId": "claude-local",
            },
            "sessionId": "remote-claude-1",
        }))
        .unwrap(),
        OwnerDoorError::Refused {
            rejection: SessionOwnerRejection::Refused(
                SessionOwnerRefusal::SettingEffectInProgress(
                    SettingEffectInProgress::PromptInProgress,
                ),
            ),
            snapshot: None,
        },
    );
    assert_eq!(public.stage, ConversationOperationFailureStage::Admission);

    // Act / Assert: with the owner's cause it is a busy race; the same public failure
    // without it would be definite.
    assert_eq!(
        drain_settlement(Err(&ObservedRunSubmissionError::OwnerBusy(public.clone()))),
        DrainSettlement::BusyRace
    );
    assert_eq!(
        drain_settlement(Err(&ObservedRunSubmissionError::Other(public))),
        DrainSettlement::Definite
    );
}

/// A submission refused for a reason other than the owner's own work, as `kind` at `stage`
/// with `effect`.
fn other(
    kind: ConversationOperationFailureKind,
    stage: ConversationOperationFailureStage,
    effect: ProviderOperationEffect,
) -> ObservedRunSubmissionError {
    ObservedRunSubmissionError::Other(refusal(kind, stage, effect))
}

/// A submission's public failure, as `kind` at `stage` with `effect`.
fn refusal(
    kind: ConversationOperationFailureKind,
    stage: ConversationOperationFailureStage,
    effect: ProviderOperationEffect,
) -> ConversationOperationFailure {
    ConversationOperationFailure {
        kind,
        stage,
        effect,
        message: NonEmptyText::try_from("refused".to_owned()).unwrap(),
        operation_id: None,
        invalid_setting: None,
        provider_code: None,
        target: None,
        endpoint: None,
        availability: None,
    }
}
