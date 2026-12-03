//! Provider-owner create budgets before and after Central registration.

use super::*;

#[test]
fn create_registration_retires_the_open_deadline_and_fences_the_setup_deadline() {
    let mut state = fresh();
    let operation = uuid(1);
    let open_deadline = OwnerDeadline::Create(operation);
    let setup_deadline = OwnerDeadline::CreateSetup(operation);
    let budget = std::time::Duration::from_secs(30);
    let started = command(&mut state, SessionOwnerCommand::Create { operation });
    assert!(started.contains(&OwnerEffect::Arm {
        deadline: open_deadline.clone(),
        budget
    }));
    let mut unanswered = state.clone();
    assert!(
        apply(&mut unanswered, OwnerEvent::Deadline(open_deadline.clone())).contains(
            &OwnerEffect::CreateSettled {
                operation,
                outcome: CreateOutcome::Failed(RemoteEffect::Unknown)
            }
        )
    );

    assert!(
        apply(
            &mut state,
            OwnerEvent::Create(CreateProgress::AwaitingRegistration { operation })
        )
        .is_empty()
    );
    assert!(!state.has_pending_deadline(&open_deadline));
    assert!(!state.has_pending_deadline(&setup_deadline));
    assert_late(&state, OwnerEvent::Deadline(open_deadline.clone()));

    let adopted = apply(
        &mut state,
        OwnerEvent::Create(CreateProgress::ProviderId {
            operation,
            provider_id: "provider-id".to_owned(),
        }),
    );
    assert!(adopted.contains(&OwnerEffect::AdoptProviderId {
        operation,
        provider_id: "provider-id".to_owned()
    }));
    assert!(adopted.contains(&OwnerEffect::Arm {
        deadline: setup_deadline.clone(),
        budget
    }));
    assert!(state.has_pending_deadline(&setup_deadline));
    assert_late(&state, OwnerEvent::Deadline(open_deadline));
    assert!(
        apply(&mut state, OwnerEvent::Deadline(setup_deadline)).contains(
            &OwnerEffect::CreateSettled {
                operation,
                outcome: CreateOutcome::Failed(RemoteEffect::Unknown)
            }
        )
    );
}
