//! The owner's own busy refusal keeps its cause across the submission boundary. Its public
//! failure is `Busy` at the admission stage, exactly what an admission that ran out of time
//! publishes, so without the typed cause the two could not be told apart.

use collaboration_protocol::{
    ConversationOperationFailureKind, ConversationOperationFailureStage, OperationId,
    ProviderOperationEffect, SessionRef,
};
use provider_session_machines::session_owner::{
    EffectInProgress, SessionOwnerRefusal, SessionOwnerRejection, SettingEffectInProgress,
};

use super::super::owner_failure;
use super::{ObservedRunSubmissionError, owner_was_busy};
use crate::session_owner_door::OwnerDoorError;

const OPERATION: &str = "019a0000-0000-7000-8000-00000000d191";

fn target() -> SessionRef {
    serde_json::from_value(serde_json::json!({
        "endpoint": {
            "serviceId": "019c0000-0000-7000-8000-00000000a101",
            "endpointId": "claude-local",
        },
        "sessionId": "remote-claude-1",
    }))
    .unwrap()
}

fn refused(refusal: SessionOwnerRefusal) -> OwnerDoorError {
    OwnerDoorError::Refused {
        rejection: SessionOwnerRejection::Refused(refusal),
        snapshot: None,
    }
}

#[test]
fn an_owner_busy_with_its_own_work_is_a_busy_run_though_it_reads_as_admission_busy() {
    // Arrange: the owner refuses because a prompt is in progress on its run.
    let error = refused(SessionOwnerRefusal::SettingEffectInProgress(
        SettingEffectInProgress::PromptInProgress,
    ));

    // Act
    let busy = owner_was_busy(&error);
    let public = owner_failure(
        OperationId::try_from(OPERATION.to_owned()).unwrap(),
        target(),
        error,
    );

    // Assert: the public failure is the admission-stage `Busy` an expired admission also
    // publishes; only the typed cause says the run itself was busy.
    assert!(busy);
    assert_eq!(public.kind, ConversationOperationFailureKind::Busy);
    assert_eq!(public.stage, ConversationOperationFailureStage::Admission);
    assert_eq!(public.effect, ProviderOperationEffect::None);
    assert!(ObservedRunSubmissionError::OwnerBusy(public.clone()).run_was_busy());
    assert!(
        !ObservedRunSubmissionError::Other(public).run_was_busy(),
        "the same public failure without the owner's cause is not a busy run"
    );
}

#[test]
fn an_owner_with_an_effect_in_progress_is_a_busy_run() {
    // Arrange: the owner refuses because a setting's cancellation is still under way.
    let error = refused(SessionOwnerRefusal::EffectInProgress(
        EffectInProgress::SettingCancelTooLate,
    ));

    // Act
    let busy = owner_was_busy(&error);
    let public = owner_failure(
        OperationId::try_from(OPERATION.to_owned()).unwrap(),
        target(),
        error,
    );

    // Assert
    assert!(busy);
    assert_eq!(public.kind, ConversationOperationFailureKind::Busy);
    assert_eq!(public.stage, ConversationOperationFailureStage::Admission);
    assert!(ObservedRunSubmissionError::OwnerBusy(public).run_was_busy());
}

#[test]
fn an_owner_refusal_for_any_other_reason_is_not_busy() {
    for error in [
        refused(SessionOwnerRefusal::QueueFull),
        refused(SessionOwnerRefusal::GenerationChanged),
        refused(SessionOwnerRefusal::SettingsUnresolved),
        OwnerDoorError::OwnerStopped,
    ] {
        assert!(!owner_was_busy(&error), "{error}");
    }
}
