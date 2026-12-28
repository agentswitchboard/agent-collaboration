//! Every way to admit a prompt, in every state of a session: it starts at once, it steers, it
//! waits and its caller is told, or it is refused. One case is named beside these: `direct` waits
//! for a setting change that ends by its own deadlines.
use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Outcome {
    Starts,
    Steers,
    /// It takes a place in the line and its caller hears that at once.
    WaitsAndIsTold,
    /// It starts, or is answered, when the setting change ends.
    WaitsForTheSetting,
    Refused,
}
use Outcome::{Refused, Starts, Steers, WaitsAndIsTold, WaitsForTheSetting};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum State {
    Loading,
    Idle,
    /// The first prompt is on its way into the store.
    HeadMarking,
    HeadParked,
    HeadComingBack,
    SettingUnderWay,
    SettingWithOneWaiting,
    Running,
    Cancelling,
    CancellingWithOneWaiting,
    /// The program works, and no prompt of ours made it.
    WorksByItself,
}

const STATES: [State; 11] = [
    State::Loading,
    State::Idle,
    State::HeadMarking,
    State::HeadParked,
    State::HeadComingBack,
    State::SettingUnderWay,
    State::SettingWithOneWaiting,
    State::Running,
    State::Cancelling,
    State::CancellingWithOneWaiting,
    State::WorksByItself,
];

const BEHIND: RecordingWait = RecordingWait {
    hold: PromptRecordingHold::SaveStalled,
    since_ms: Some(7),
    behind_for: None,
};

fn prompt(input: &OwnerInput, admission: PromptAdmission) -> SessionOwnerCommand {
    SessionOwnerCommand::Prompt {
        input: input.clone(),
        admission,
    }
}

fn session_in(state: State) -> (SessionOwnerState, SessionGeneration) {
    let mut owner = fresh();
    if state == State::Loading {
        let run = open_wire(&mut owner, 1);
        return (owner, run.generation);
    }
    let generation = restore_live(&mut owner, 1).generation;
    let head = input(generation, 2);
    match state {
        State::Loading | State::Idle => {}
        State::HeadMarking => {
            command(&mut owner, prompt(&head, PromptAdmission::Queue));
        }
        State::HeadParked => {
            command(&mut owner, prompt(&head, PromptAdmission::Queue));
            apply(
                &mut owner,
                OwnerEvent::Store(SessionStoreResult::QueuedDispatchBusy {
                    input: head,
                    attempt: uuid(3),
                    recording: Some(BEHIND),
                }),
            );
        }
        State::HeadComingBack => {
            command(&mut owner, prompt(&head, PromptAdmission::Queue));
            let offered = apply(&mut owner, mark_prompt(&head));
            apply(
                &mut owner,
                OwnerEvent::PromptRecordingBlocked {
                    authorization: authorization(&offered),
                    reason: BEHIND,
                },
            );
        }
        State::SettingUnderWay | State::SettingWithOneWaiting => {
            command(
                &mut owner,
                SessionOwnerCommand::Set {
                    input: head.input,
                    setting: OwnerSetting {
                        change: RunAttempt {
                            generation,
                            attempt: SettingApplication(uuid(4)),
                        },
                        kind: ProviderSettingKind::Mode,
                    },
                    value: SettingValueId("plan".into()),
                    expected_model: None,
                },
            );
            if state == State::SettingWithOneWaiting {
                command(
                    &mut owner,
                    prompt(&input(generation, 5), PromptAdmission::Queue),
                );
            }
        }
        State::Running => {
            send_prompt(&mut owner, &head);
        }
        State::Cancelling | State::CancellingWithOneWaiting => {
            send_prompt(&mut owner, &head);
            if state == State::CancellingWithOneWaiting {
                command(
                    &mut owner,
                    prompt(&input(generation, 5), PromptAdmission::Queue),
                );
            }
            let cancel = authorization(&command(
                &mut owner,
                SessionOwnerCommand::CancelTurn {
                    generation,
                    turn: head.turn,
                },
            ));
            for step in [
                DispatchResult::CancelDrainFinished(cancel.clone()),
                DispatchResult::CancelTaken {
                    authorization: cancel,
                    drain: CancelDrainReport::Drained,
                },
            ] {
                apply(&mut owner, OwnerEvent::Dispatch(step));
            }
            assert!(matches!(
                owner.snapshot().turn,
                SessionTurn::Cancelling { .. }
            ));
        }
        State::WorksByItself => {
            apply(
                &mut owner,
                OwnerEvent::ObservedActivity {
                    run: generation,
                    activity: switchboard_harness_contracts::ObservedRunActivity::Running,
                },
            );
            assert!(owner.snapshot().unattributed_running);
        }
    }
    (owner, generation)
}

/// What the rule says: what cannot start now waits and is told, a running turn is steered when
/// the agent takes steers, and only who does not want to wait is refused.
fn expected(state: State, admission: PromptAdmission) -> Outcome {
    match (admission, state) {
        (_, State::Idle) => Starts,
        (PromptAdmission::DirectWhenIdle, _) => Refused,
        (PromptAdmission::Direct, State::Loading) => WaitsAndIsTold,
        (PromptAdmission::Direct, State::SettingUnderWay) => WaitsForTheSetting,
        (PromptAdmission::Direct, _) => Refused,
        (
            PromptAdmission::Auto { steering_supported }
            | PromptAdmission::DeliveryAuto { steering_supported },
            State::Running,
        ) if steering_supported => Steers,
        (PromptAdmission::Auto { .. }, State::Running) => Refused,
        (
            PromptAdmission::Queue
            | PromptAdmission::Auto { .. }
            | PromptAdmission::DeliveryAuto { .. },
            _,
        ) => WaitsAndIsTold,
    }
}

fn outcome(
    owner: &SessionOwnerState,
    event: OwnerEvent,
    asked: &OwnerInput,
    admission: PromptAdmission,
) -> Outcome {
    let effects = match decide(owner, event) {
        Ok(decision) => decision.effects.effects,
        Err(SessionOwnerRejection::Refused(_)) => return Refused,
        Err(SessionOwnerRejection::IgnoredLate) => panic!("nobody answers {asked:?}"),
    };
    let placed = |kind| {
        effects.iter().any(|effect| {
            matches!(effect, OwnerEffect::RecordDeliveryEvidence(placement)
                if placement.kind == kind && placement.input.operation == asked.operation)
        })
    };
    let told = effects.contains(&OwnerEffect::InputQueued(asked.clone()))
        || placed(DeliveryPlacementKind::Queue);
    let starts = placed(DeliveryPlacementKind::Start)
        || effects.iter().any(|effect| match effect {
            OwnerEffect::Store(SessionStoreRequest::MarkDispatch(mark)) => mark.input == *asked,
            OwnerEffect::Store(SessionStoreRequest::MarkQueuedDispatch(input)) => input == asked,
            _ => false,
        });
    let steers = placed(DeliveryPlacementKind::Steer)
        || effects.iter().any(|effect| {
            matches!(effect, OwnerEffect::Store(SessionStoreRequest::MarkSteerDispatch(input))
                if input.operation == asked.operation)
        });
    match (starts, steers, told) {
        // `queue` on an idle session is told that it was taken, and starts.
        (true, false, _) => Starts,
        (false, true, false) => Steers,
        (false, false, true) => WaitsAndIsTold,
        (false, false, false) if admission == PromptAdmission::Direct => WaitsForTheSetting,
        other => panic!("an outcome that nobody named: {other:?} for {effects:?}"),
    }
}

#[test]
fn a_prompt_starts_steers_waits_and_is_told_or_is_refused() {
    let admissions = [
        PromptAdmission::Queue,
        PromptAdmission::Direct,
        PromptAdmission::DirectWhenIdle,
        PromptAdmission::Auto {
            steering_supported: false,
        },
        PromptAdmission::Auto {
            steering_supported: true,
        },
        PromptAdmission::DeliveryAuto {
            steering_supported: false,
        },
        PromptAdmission::DeliveryAuto {
            steering_supported: true,
        },
    ];
    for state in STATES {
        for admission in admissions {
            let (owner, generation) = session_in(state);
            let asked = input(generation, 9);

            let seen = outcome(
                &owner,
                OwnerEvent::Command(prompt(&asked, admission)),
                &asked,
                admission,
            );

            assert_eq!(seen, expected(state, admission), "{admission:?}, {state:?}");
            // The same prompt as a delivery: its evidence is asked for where it would be told.
            if matches!(
                admission,
                PromptAdmission::Queue | PromptAdmission::DeliveryAuto { .. }
            ) {
                let delivery = SessionOwnerCommand::PlaceDelivery {
                    input: asked.clone(),
                    delivery: DeliveryInput::Prompt {
                        admission,
                        selected: Vec::new(),
                    },
                };
                let seen = outcome(&owner, OwnerEvent::Command(delivery), &asked, admission);
                let expected = if admission == PromptAdmission::Queue {
                    WaitsAndIsTold
                } else {
                    expected(state, admission)
                };
                assert_eq!(seen, expected, "delivered {admission:?}, {state:?}");
            }
        }
    }
}

/// The exception ends by itself, whatever the program does: nobody hands the change over in time,
/// or the program never answers it.
#[test]
fn a_direct_prompt_waits_for_a_setting_only_as_long_as_its_deadlines() {
    for handed_over in [false, true] {
        let (mut owner, generation) = session_in(State::Idle);
        let setting = OwnerSetting {
            change: RunAttempt {
                generation,
                attempt: SettingApplication(uuid(4)),
            },
            kind: ProviderSettingKind::Mode,
        };
        let change = command(
            &mut owner,
            SessionOwnerCommand::Set {
                input: input(generation, 2).input,
                setting,
                value: SettingValueId("plan".into()),
                expected_model: None,
            },
        );
        let change = authorization(&change);
        let asked = input(generation, 9);
        assert_eq!(
            command(&mut owner, prompt(&asked, PromptAdmission::Direct)),
            []
        );

        let end = if handed_over {
            apply(
                &mut owner,
                OwnerEvent::Dispatch(DispatchResult::Taken(change)),
            );
            deadline(&mut owner, OwnerDeadline::SettingWire(setting))
        } else {
            deadline(&mut owner, OwnerDeadline::Enqueue(change.clone()));
            apply(
                &mut owner,
                OwnerEvent::Dispatch(DispatchResult::Revoked(change)),
            )
        };

        if handed_over {
            // Whether the change was made is unknown, so no prompt may start on it.
            assert!(
                end.contains(&OwnerEffect::Reply(SessionOwnerReply::InputUnsent {
                    input: asked,
                    reason: RevokeReason::SettingsUnresolved,
                })),
                "{end:?}"
            );
        } else {
            assert!(
                end.iter().any(|effect| matches!(
                    effect,
                    OwnerEffect::Store(SessionStoreRequest::MarkDispatch(mark))
                        if mark.input == asked
                )),
                "{end:?}"
            );
        }
    }
}
