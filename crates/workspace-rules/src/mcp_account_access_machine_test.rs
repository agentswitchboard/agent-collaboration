use super::{
    McpAccountAccessEffect as Effect, McpAccountAccessEvent as Event,
    McpAccountAccessMachine as Machine, McpAccountAccessOutcomeError as Outcome,
    McpAccountAccessRefusal as Refusal, McpAccountAccessStatus as Status,
};
use central_engine_test_support::reach::ReachTracker;
use state_machine_core::{
    RefusalTag, StateMachine, StateTag, TransitionError, check_state_machine_transitions,
};
use workspace_model::mcp_control_plane::McpCeremonyId;

const CEREMONIES: [&str; 3] = [
    "019f0000-0000-7000-8000-00000000c001",
    "019f0000-0000-7000-8000-00000000c002",
    "019f0000-0000-7000-8000-00000000c003",
];

fn ceremony(index: usize) -> McpCeremonyId {
    CEREMONIES[index].parse().unwrap()
}

fn every_status() -> Vec<Status> {
    vec![
        Status::new_awaiting_ceremony(ceremony(0)),
        Status::Connected {
            generation: 1,
            pending_ceremony: None,
            last_activated: Some(ceremony(0)),
        },
        Status::Connected {
            generation: 1,
            pending_ceremony: Some(ceremony(1)),
            last_activated: Some(ceremony(0)),
        },
        Status::Disconnecting {
            generation: 2,
            last_activated: Some(ceremony(0)),
        },
        Status::Disconnected {
            generation: 2,
            last_activated: Some(ceremony(0)),
        },
    ]
}

fn every_event() -> Vec<Event> {
    let mut events = vec![Event::DisconnectAccount];
    for index in 0..CEREMONIES.len() {
        events.push(Event::StartCeremony {
            ceremony: ceremony(index),
        });
        for prior in 0..=3 {
            events.push(Event::ActivateAccount {
                ceremony: ceremony(index),
                expected_prior_generation: prior,
                target_generation: prior + 1,
            });
        }
    }
    for generation in 0..=3 {
        events.push(Event::CompleteDisconnect {
            disconnect_generation: generation,
        });
    }
    events
}

#[test]
fn the_machine_takes_exactly_its_declared_moves() {
    let cases = every_status().into_iter().flat_map(|status| {
        every_event()
            .into_iter()
            .map(move |event| (status.clone(), event))
    });
    assert_eq!(check_state_machine_transitions::<Machine>(cases), Ok(()));
}

/// F03: a stale or cancelled ceremony never activates; the exact last
/// activation retried after a lost ack is idempotent.
#[test]
fn only_the_pending_ceremony_activates_and_a_lost_ack_retry_is_idempotent() {
    let fresh = Status::new_awaiting_ceremony(ceremony(0));
    let (replaced, _) = Machine::apply(
        &fresh,
        Event::StartCeremony {
            ceremony: ceremony(1),
        },
    )
    .unwrap();
    let stale = Event::ActivateAccount {
        ceremony: ceremony(0),
        expected_prior_generation: 0,
        target_generation: 1,
    };
    assert_eq!(
        Machine::apply(&replaced, stale),
        Err(Outcome::Refused(Refusal::StaleOrCancelledCeremony))
    );
    let activate = Event::ActivateAccount {
        ceremony: ceremony(1),
        expected_prior_generation: 0,
        target_generation: 1,
    };
    let (connected, effects) = Machine::apply(&replaced, activate.clone()).unwrap();
    assert_eq!(
        effects,
        vec![Effect::Activated {
            ceremony: ceremony(1),
            generation: 1
        }]
    );
    assert_eq!(
        Machine::apply(&connected, activate),
        Ok((
            connected.clone(),
            vec![Effect::AlreadyActivated {
                ceremony: ceremony(1),
                generation: 1
            }]
        ))
    );
}

/// A disconnect invalidates an in-flight ceremony even when that ceremony's
/// proposed target equals the disconnect generation, and a late completion
/// never moves a newer generation back.
#[test]
fn a_disconnect_fences_in_flight_ceremonies_and_late_completions() {
    let live = Status::Connected {
        generation: 1,
        pending_ceremony: Some(ceremony(1)),
        last_activated: Some(ceremony(0)),
    };
    let (disconnecting, effects) = Machine::apply(&live, Event::DisconnectAccount).unwrap();
    assert_eq!(
        effects,
        vec![Effect::PurgeCredential {
            disconnect_generation: 2
        }]
    );
    assert_eq!(
        Machine::apply(
            &disconnecting,
            Event::ActivateAccount {
                ceremony: ceremony(1),
                expected_prior_generation: 1,
                target_generation: 2,
            }
        ),
        Err(Outcome::Refused(Refusal::StaleOrCancelledCeremony))
    );
    assert_eq!(
        Machine::apply(&disconnecting, Event::DisconnectAccount),
        Err(Outcome::Refused(Refusal::AlreadyDisconnecting))
    );
    assert_eq!(
        Machine::apply(
            &disconnecting,
            Event::CompleteDisconnect {
                disconnect_generation: 1
            }
        ),
        Err(Outcome::Refused(Refusal::StaleDisconnectCompletion))
    );
    let (disconnected, _) = Machine::apply(
        &disconnecting,
        Event::CompleteDisconnect {
            disconnect_generation: 2,
        },
    )
    .unwrap();
    // Reconnecting reuses the tombstone and activates the next generation.
    let (replacing, _) = Machine::apply(
        &disconnected,
        Event::StartCeremony {
            ceremony: ceremony(2),
        },
    )
    .unwrap();
    let (reconnected, _) = Machine::apply(
        &replacing,
        Event::ActivateAccount {
            ceremony: ceremony(2),
            expected_prior_generation: 2,
            target_generation: 3,
        },
    )
    .unwrap();
    assert_eq!(reconnected.generation(), 3);
    assert_eq!(
        Machine::apply(
            &reconnected,
            Event::CompleteDisconnect {
                disconnect_generation: 2
            }
        ),
        Err(Outcome::Refused(Refusal::StaleDisconnectCompletion))
    );
}

const ACCESS_REACH: [&str; 11] = [
    "replacing->replacing",
    "connected->connected",
    "disconnected->replacing",
    "replacing->connected",
    "replacing->disconnecting",
    "connected->disconnecting",
    "disconnecting->disconnected",
    "already activated",
    "refused:stale_or_cancelled_ceremony",
    "refused:already_disconnecting",
    "refused:stale_disconnect_completion",
];

/// V2 campaign: generations never go back, an activation only ever uses the
/// ceremony started last since the latest disconnect, and every edge and
/// refusal is reached.
#[test]
fn generated_sagas_never_revive_a_cancelled_ceremony() {
    let mut reach = ReachTracker::new(&ACCESS_REACH);
    hegel::Hegel::new(|case| saga_keeps_generation_fences(&case, &mut reach))
        .settings(hegel::Settings::new().test_cases(600))
        .run();
    eprintln!("mcp account access reach: {reach:?}");
    reach.assert_all_reached();
}

fn label(text: &str) -> &'static str {
    ACCESS_REACH
        .iter()
        .find(|known| **known == text)
        .copied()
        .unwrap_or("unknown")
}

fn saga_keeps_generation_fences(case: &hegel::TestCase, reach: &mut ReachTracker) {
    use hegel::generators as gs;
    let mut status = Status::new_awaiting_ceremony(ceremony(0));
    // The independent oracle: the one ceremony allowed to activate now.
    let mut authorized = Some(ceremony(0));
    let events = case.draw(gs::vecs(gs::sampled_from(every_event())).max_size(12));
    let mut seen = Vec::new();
    for event in events {
        let from = status.state_tag();
        let before = status.generation();
        match <Machine as StateMachine>::transition(&status, event.clone()) {
            Ok((next, effects)) => {
                assert!(next.generation() >= before);
                for effect in &effects {
                    match effect {
                        Effect::Activated { ceremony, .. } => {
                            assert_eq!(Some(ceremony), authorized.as_ref());
                            authorized = None;
                        }
                        Effect::CeremonyPrepared { ceremony, .. } => {
                            authorized = Some(ceremony.clone());
                        }
                        Effect::PurgeCredential { .. } => authorized = None,
                        Effect::AlreadyActivated { .. } => seen.push("already activated"),
                    }
                }
                if !effects
                    .iter()
                    .any(|effect| matches!(effect, Effect::AlreadyActivated { .. }))
                {
                    seen.push(label(&format!("{from}->{}", next.state_tag())));
                }
                status = next;
            }
            Err(TransitionError::Domain(refusal)) => {
                seen.push(label(&format!("refused:{}", refusal.refusal_tag())));
            }
            Err(_) => {}
        }
    }
    assert!(!seen.contains(&"unknown"), "{seen:?}");
    for reached in seen {
        reach.mark(reached);
    }
}
