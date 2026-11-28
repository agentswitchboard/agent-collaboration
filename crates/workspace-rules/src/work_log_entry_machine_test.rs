use state_machine_core::{StateMachine, TransitionError, check_state_machine_transitions};
use workspace_model::WorkLogCategory;

use super::{
    WorkLogEntryEffect, WorkLogEntryEvent, WorkLogEntryMachine, WorkLogEntryRefusal,
    WorkLogEntryState,
};

const CATEGORIES: [WorkLogCategory; 3] = [
    WorkLogCategory::DecisionAgent,
    WorkLogCategory::DecisionOwner,
    WorkLogCategory::Log,
];

#[test]
fn the_reducer_takes_exactly_the_declared_table_for_every_state_and_event() {
    // Arrange
    let mut cases = Vec::new();
    for category in CATEGORIES {
        for by in CATEGORIES {
            cases.push((
                WorkLogEntryState::Current { category },
                WorkLogEntryEvent::SupersededBy { category: by },
            ));
        }
        cases.push((
            WorkLogEntryState::Superseded,
            WorkLogEntryEvent::SupersededBy { category },
        ));
    }

    // Act / Assert
    assert_eq!(
        check_state_machine_transitions::<WorkLogEntryMachine>(cases),
        Ok(())
    );
}

#[test]
fn an_owner_decision_is_superseded_only_by_an_owner_decision_and_only_once() {
    // Arrange
    let owner = WorkLogEntryState::Current {
        category: WorkLogCategory::DecisionOwner,
    };
    let by = |category| WorkLogEntryEvent::SupersededBy { category };

    // Act / Assert: every pairing, against its expected outcome as a literal table.
    for (state, event, expected) in [
        (owner, by(WorkLogCategory::DecisionOwner), Ok(())),
        (
            owner,
            by(WorkLogCategory::DecisionAgent),
            Err(WorkLogEntryRefusal::OwnerDecisionSupersededOnlyByOwner),
        ),
        (
            owner,
            by(WorkLogCategory::Log),
            Err(WorkLogEntryRefusal::OwnerDecisionSupersededOnlyByOwner),
        ),
        (
            WorkLogEntryState::Current {
                category: WorkLogCategory::Log,
            },
            by(WorkLogCategory::DecisionAgent),
            Ok(()),
        ),
        (
            WorkLogEntryState::Current {
                category: WorkLogCategory::DecisionAgent,
            },
            by(WorkLogCategory::DecisionOwner),
            Ok(()),
        ),
        (
            WorkLogEntryState::Superseded,
            by(WorkLogCategory::DecisionOwner),
            Err(WorkLogEntryRefusal::AlreadySuperseded),
        ),
    ] {
        let result = WorkLogEntryMachine::transition(&state, event);
        match expected {
            Ok(()) => assert_eq!(
                result,
                Ok((
                    WorkLogEntryState::Superseded,
                    vec![WorkLogEntryEffect::MarkSuperseded]
                )),
                "{state:?} {event:?}"
            ),
            Err(refusal) => assert_eq!(
                result,
                Err(TransitionError::Domain(refusal)),
                "{state:?} {event:?}"
            ),
        }
    }
}
