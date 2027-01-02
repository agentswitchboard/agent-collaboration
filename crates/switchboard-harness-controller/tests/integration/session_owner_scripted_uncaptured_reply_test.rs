//! A turn whose reply text was missed still ended. The session goes on with its queue, and only
//! the prompt that lost its text fails (T-0169).
use super::*;
use provider_session_machines::session_owner::{PromptCompletion, RevokeReason, WireOutcome};
use session_event_model::LocalCause;
use switchboard_harness_controller::external_provider_supervisor::{
    OperationFailureCause, provider_owner_prompt::prompt_failure_mapping::reported_prompt_failure,
};

/// Ends the first of two prompts with `outcome`, with the second waiting in line behind it.
async fn end_first_of_two(
    setup: &mut ScriptedSession,
    owner: &SessionOwnerAddress,
    outcome: WireOutcome<PromptCompletion>,
) -> (
    OwnerInput,
    OwnedSettlement,
    OwnerInput,
    oneshot::Receiver<OwnedSettlement>,
) {
    let (first, authorization, first_terminal) = held_prompt(setup, owner).await;
    let queued = setup.input(owner, TurnId(Uuid::now_v7())).await;
    let caller = start_delivery(
        owner,
        queued.clone(),
        SessionOwnerCommand::Prompt {
            input: queued.clone(),
            admission: PromptAdmission::Queue,
        },
    )
    .await;
    assert_eq!(caller.accepted.await.unwrap(), InputAcceptance::Queued);
    assert_eq!(
        setup
            .script
            .finish_prompt_as(authorization.incarnation, outcome),
        Some(authorization)
    );
    let ended = first_terminal.await.expect("the first prompt settles");
    (first, ended, queued, caller.terminal)
}

#[tokio::test]
async fn a_missed_reply_fails_its_own_prompt_and_the_queued_one_still_runs() {
    let mut setup = ScriptedSession::load_saved(ScriptControls {
        work: ScriptedWork::HoldPromptReply,
        ..Default::default()
    })
    .await;
    let owner = setup.owner();
    let incarnation = owner.snapshots().borrow().owner.incarnation;

    let (first, ended, queued, queued_terminal) = end_first_of_two(
        &mut setup,
        &owner,
        WireOutcome::Confirmed(PromptCompletion {
            turn_usage: None,
            stop_reason: StopReason::EndTurn,
            local_cause: Some(LocalCause::Other("outputNotCaptured".to_owned())),
            response: String::new(),
        }),
    )
    .await;

    assert!(ended.saved);
    assert_eq!(
        reported_prompt_failure(&ended.reply),
        Some(OperationFailureCause::OutputNotCaptured),
        "{:?}",
        ended.reply
    );
    // The effect is known, so nothing waits for a reconciliation.
    check_reopened_operation(
        &setup,
        first.operation,
        ProviderOperationStage::Terminal,
        ProviderOperationEffect::Applied,
        ProviderReconciliationState::Confirmed,
    )
    .await;
    let taken = exact_prompt_take(&mut setup.observations, incarnation, &queued).await;
    assert_eq!(setup.script.finish_prompt(incarnation), Some(taken));
    assert_prompt_end(
        &queued,
        queued_terminal.await.expect("the queued prompt runs"),
    );
    // And the session takes another prompt after both.
    let (next, authorization, next_terminal) = held_prompt(&mut setup, &owner).await;
    assert_eq!(setup.script.finish_prompt(incarnation), Some(authorization));
    assert_prompt_end(&next, next_terminal.await.expect("the next prompt runs"));
    setup.door.shutdown().await;
}

/// The control: with no answer at all nobody knows what the turn did, so the queue behind it is
/// not sent.
#[tokio::test]
async fn a_turn_with_no_answer_still_returns_the_queue_behind_it() {
    let mut setup = ScriptedSession::load_saved(ScriptControls {
        work: ScriptedWork::HoldPromptReply,
        ..Default::default()
    })
    .await;
    let owner = setup.owner();

    let (first, _, queued, queued_terminal) =
        end_first_of_two(&mut setup, &owner, WireOutcome::Unknown).await;

    let returned = queued_terminal.await.expect("the queued prompt settles");
    assert!(
        matches!(
            &returned.reply,
            SessionOwnerReply::InputUnsent {
                input,
                reason: RevokeReason::EarlierOutcomeUnknown { operation },
            } if *input == queued && *operation == first.operation
        ),
        "{:?}",
        returned.reply
    );
    assert!(observations(&mut setup).is_empty(), "nothing more was sent");
    check_reopened_operation(
        &setup,
        first.operation,
        ProviderOperationStage::Terminal,
        ProviderOperationEffect::Unknown,
        ProviderReconciliationState::Unresolved,
    )
    .await;
    setup.door.shutdown().await;
}
