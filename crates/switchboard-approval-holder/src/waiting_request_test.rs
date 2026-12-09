use super::{LinkAttemptDisposition, LinkCallAnswer};
use approval_request_protocol::{
    ApprovalOffer, CancelReason, DeliverEndingReply, DeliverEndingRequest, Ending,
    ErasedApprovalMarker, HolderStopCause, OfferedOption, OfferedOptionId, OfferedOptions,
    OptionEffect, OptionLifetime, ProviderHolder, ProviderStopCause, Raise, RaiseReply,
    StopReceiptEnding, StopReply, StopRequest,
};
use state_machine_core::{EventTag, StateMachine, StateTag, Transition, TransitionError};

use super::{
    LocalNegative, ProviderReply, RaiseRefusal, WaitEffect, WaitEvent, WaitState, WaitingRequest,
    WriterOutcome,
    gate_access::{GateWaitEvent, step_under_gate},
};
use approval_request_protocol::RegisterRunReply;
use std::sync::OnceLock;
use switchboard_run_gate::{
    CallAttempt, CallKey, DialAttempt, LinkAttempt, RunAuthority, RunGate, RunGateEvent,
    RunGateState,
};

#[path = "waiting_request_test/stop_and_refusal_test.rs"]
mod stop_and_refusal;

type Wait = WaitingRequest<u8, u8, u8>;
type State = WaitState<u8, u8>;
type Event = WaitEvent<u8, u8>;
type Effect = WaitEffect<u8, u8, u8>;

#[derive(Clone)]
enum Input {
    Local(Event),
    UnderGate {
        gate: &'static RunGateState<u8, u8>,
        event: GateWaitEvent<u8, u8>,
    },
}

impl From<Event> for Input {
    fn from(event: Event) -> Self {
        Self::Local(event)
    }
}

impl EventTag for Input {
    fn event_tag(&self) -> &'static str {
        match self {
            Self::Local(event) => event.event_tag(),
            Self::UnderGate { event, .. } => event.event_tag(),
        }
    }
}

fn transition(
    state: &State,
    input: impl Into<Input>,
) -> state_machine_core::StateMachineResult<Wait> {
    match input.into() {
        Input::Local(event) => Wait::transition(state, event),
        Input::UnderGate { gate, event } => step_under_gate(state, gate, event),
    }
}

fn authority() -> RunAuthority<u8> {
    RunAuthority {
        enrollment: 1,
        router_run: raise().router_run().clone(),
    }
}

fn ending_reply(reply: DeliverEndingReply) -> Effect {
    Effect::EndingReply {
        authority: authority(),
        link: call(1, 0).link,
        reply,
    }
}
const RESPONDER: u8 = 3;
const STOP_CAUSE: ProviderStopCause = ProviderStopCause::TurnStopped;

fn raise() -> Raise {
    Raise::ProviderApproval {
        request_id: "01890f2e-7b4c-7cc0-98c4-000000000002".parse().unwrap(),
        holder: ProviderHolder {
            session_id: "01890f2e-7b4c-7cc0-98c4-000000000003".parse().unwrap(),
            router_run: "01890f2e-7b4c-7cc0-98c4-000000000001".parse().unwrap(),
        },
        offer: ApprovalOffer {
            title: "Provider approval".to_owned().try_into().unwrap(),
            description: None,
            subject: None,
            options: OfferedOptions::new(vec![OfferedOption {
                id: OfferedOptionId::new(1).unwrap(),
                label: "Allow".to_owned().try_into().unwrap(),
                effect: OptionEffect::Allow,
                lasts: OptionLifetime::ThisRequest {},
            }])
            .unwrap(),
        },
    }
}

fn apply(state: &mut State, input: impl Into<Input>) -> Vec<Effect> {
    let input = input.into();
    let event_tag = input.event_tag();
    let declared = match &input {
        Input::UnderGate { .. } => GateWaitEvent::<u8, u8>::transitions(),
        Input::Local(_) => Wait::transitions(),
    };
    let (next, effects) = transition(state, input).unwrap();
    assert!(declared.contains(&Transition {
        from: state.state_tag(),
        event: event_tag,
        to: next.state_tag(),
        terminal: next.is_terminal(),
    }));
    *state = next;
    effects
}

fn call(connection: u8, attempt: u64) -> CallKey<u8> {
    CallKey {
        link: LinkAttempt {
            connection,
            dial: DialAttempt::new(u64::from(connection)),
        },
        attempt: CallAttempt::new(attempt),
    }
}

fn ready_gate(connection: u8) -> &'static RunGateState<u8, u8> {
    static GATES: [OnceLock<RunGateState<u8, u8>>; 2] = [const { OnceLock::new() }; 2];
    GATES[usize::from(connection - 1)].get_or_init(|| {
        let authority = authority();
        let key = call(connection, 0);
        let mut gate = RunGateState::new(authority.clone());
        for event in [
            RunGateEvent::DialStarted {
                link: key.link.clone(),
            },
            RunGateEvent::Welcome {
                authority,
                link: key.link.clone(),
            },
            RunGateEvent::PublishRegistration { call: key.clone() },
            RunGateEvent::RegistrationReply {
                call: key,
                reply: RegisterRunReply::Registered {},
            },
        ] {
            gate = RunGate::transition(&gate, event).unwrap().0;
        }
        gate
    })
}

fn publish(connection: u8, attempt: u64) -> Input {
    Input::UnderGate {
        gate: ready_gate(connection),
        event: GateWaitEvent::Publish {
            authority: authority(),
            call: call(connection, attempt),
        },
    }
}

fn deliver(request: DeliverEndingRequest) -> Input {
    Input::UnderGate {
        gate: ready_gate(1),
        event: GateWaitEvent::DeliverEnding {
            authority: authority(),
            link: call(1, 0).link,
            request,
        },
    }
}

fn bound() -> State {
    State::bound(raise(), RESPONDER).unwrap()
}

fn published() -> State {
    let mut state = bound();
    assert_eq!(
        apply(&mut state, publish(1, 1)),
        [Effect::Raise {
            call: call(1, 1),
            authority: authority(),
            request: raise()
        }]
    );
    state
}

fn claimed() -> (State, DeliverEndingRequest, ProviderReply) {
    let mut state = published();
    let ending = DeliverEndingRequest::from_raise(&raise(), Ending::TimedOut {}).unwrap();
    let reply = ProviderReply::CentralEnding(ending.ending().clone());
    assert_eq!(
        apply(&mut state, deliver(ending.clone())),
        [ending_reply(DeliverEndingReply::Received {})]
    );
    assert_eq!(state.claimed_reply(), Some((&RESPONDER, &reply)));
    (state, ending, reply)
}

fn permit(state: &mut State, reply: &ProviderReply) {
    assert!(
        apply(
            state,
            Event::TakeFinalPermit {
                responder: RESPONDER,
                reply: reply.clone()
            }
        )
        .is_empty()
    );
}

fn start(reply: &ProviderReply) -> Event {
    Event::StartWrite {
        responder: RESPONDER,
        reply: reply.clone(),
    }
}

fn finish(outcome: WriterOutcome) -> Event {
    Event::WriteFinished {
        responder: RESPONDER,
        outcome,
    }
}

#[test]
fn finished_and_released_exact_offer_is_not_held_and_never_writes_twice() {
    let (mut state, ending, reply) = claimed();
    let different = DeliverEndingRequest::from_raise(
        &raise(),
        Ending::Cancelled {
            reason: CancelReason::RequesterGone {},
        },
    )
    .unwrap();
    let conflict = apply(&mut state, deliver(different));
    assert!(matches!(conflict.as_slice(),
        [Effect::EndingConflict { request_id, .. }, Effect::EndingReply { reply: DeliverEndingReply::EndingDiffers {}, .. }]
            if request_id == ending.request_id()));
    assert_eq!(
        apply(&mut state, deliver(ending.clone())),
        [ending_reply(DeliverEndingReply::Received {})]
    );
    permit(&mut state, &reply);
    assert_eq!(
        apply(&mut state, start(&reply)),
        [Effect::Submit {
            responder: RESPONDER,
            reply: reply.clone()
        }]
    );
    assert_eq!(
        apply(&mut state, finish(WriterOutcome::WriteReturned)),
        [
            Effect::ReleaseBinding {
                responder: RESPONDER
            },
            Effect::WriterResolved {
                responder: RESPONDER,
                outcome: WriterOutcome::WriteReturned
            },
        ]
    );

    assert!(!state.holds_place());
    assert!(!state.may_be_forgotten());
    apply(
        &mut state,
        Event::AttemptSettled {
            call: call(1, 1),
            disposition: LinkAttemptDisposition::AnswerLost,
        },
    );
    assert_eq!(
        apply(&mut state, deliver(ending)),
        [ending_reply(DeliverEndingReply::NotHeld {})],
        "the authoritative identical offer after release has no retained claim"
    );
    assert_eq!(
        Wait::transition(&state, start(&reply)),
        Err(TransitionError::Stale)
    );
}

/// The race is one of four fixed orders, so every order runs on every build.
#[test]
fn one_capability_across_ending_local_negative_withdrawal_and_fence() {
    for race in 0..=3 {
        check_one_capability_race(race);
    }
}

/// Race 0: withdrawal before start; 1: authority ends before start; 2: a local Stop displaces
/// the ending with a local negative; 3: the ending starts, then Stop and authority end race it.
fn check_one_capability_race(race: u8) {
    let (mut state, _, ending) = claimed();
    assert_eq!(
        Wait::transition(
            &state,
            Event::TakeFinalPermit {
                responder: 4,
                reply: ending.clone()
            }
        ),
        Err(TransitionError::Stale),
    );
    permit(&mut state, &ending);

    match race {
        0 => {
            let effects = apply(
                &mut state,
                Event::CapabilityWithdrawn {
                    responder: RESPONDER,
                },
            );
            assert_eq!(
                effects,
                [Effect::ReleaseBinding {
                    responder: RESPONDER
                }]
            );
            assert_eq!(
                Wait::transition(&state, start(&ending)),
                Err(TransitionError::Stale),
                "withdrawal before start must prevent the submission"
            );
        }
        1 => {
            let effects = apply(&mut state, Event::AuthorityEnded);
            assert_eq!(
                Wait::transition(&state, start(&ending)),
                Err(TransitionError::Stale),
                "terminal authority before start must prevent the submission"
            );
            assert_eq!(
                effects,
                [Effect::ReleaseBinding {
                    responder: RESPONDER
                }]
            );
        }
        2 => {
            assert!(
                apply(
                    &mut state,
                    Event::LocalStop {
                        cause: HolderStopCause::TurnStopped
                    }
                )
                .is_empty()
            );
            let negative = ProviderReply::LocalNegative(LocalNegative::Stopped(STOP_CAUSE));
            permit(&mut state, &negative);
            assert_eq!(
                Wait::transition(&state, start(&ending)),
                Err(TransitionError::Stale),
                "the displaced ending cannot spend the local negative's permit"
            );
            assert_eq!(
                apply(&mut state, start(&negative)),
                [Effect::Submit {
                    responder: RESPONDER,
                    reply: negative.clone()
                },]
            );
            assert_eq!(
                Wait::transition(&state, start(&negative)),
                Err(TransitionError::Stale),
                "the responder is already spent once the negative started"
            );
            apply(&mut state, finish(WriterOutcome::NotSubmitted));
        }
        _ => {
            assert_eq!(
                apply(&mut state, start(&ending)),
                [Effect::Submit {
                    responder: RESPONDER,
                    reply: ending.clone()
                },]
            );
            assert!(
                apply(
                    &mut state,
                    Event::LocalStop {
                        cause: HolderStopCause::TurnStopped
                    }
                )
                .is_empty(),
                "a local Stop cannot displace a started write"
            );
            assert_eq!(
                apply(&mut state, Event::AuthorityEnded),
                [Effect::ReleaseBinding {
                    responder: RESPONDER
                }]
            );
            assert_eq!(
                Wait::transition(&state, start(&ending)),
                Err(TransitionError::Stale)
            );
            assert_eq!(
                apply(&mut state, finish(WriterOutcome::OutcomeUnknown)),
                [Effect::WriterResolved {
                    responder: RESPONDER,
                    outcome: WriterOutcome::OutcomeUnknown
                },]
            );
        }
    }
    assert!(!state.holds_place());
}

#[test]
fn a_writer_result_describes_only_the_local_submission() {
    for observed in [
        WriterOutcome::NotSubmitted,
        WriterOutcome::WriteReturned,
        WriterOutcome::OutcomeUnknown,
    ] {
        let (mut state, _, reply) = claimed();
        permit(&mut state, &reply);
        apply(&mut state, start(&reply));
        assert_eq!(
            apply(&mut state, finish(observed)),
            [
                Effect::ReleaseBinding {
                    responder: RESPONDER
                },
                Effect::WriterResolved {
                    responder: RESPONDER,
                    outcome: observed
                },
            ],
            "only the observed local writer result can be surfaced"
        );
        assert!(!state.holds_place());
    }
}
