use approval_request_protocol::{
    CancelReason, DeliverEndingRequest, Ending, Raise, RaiseReceipt, RaiseReply, RegisterRunReply,
    RunRefusal, StopReceiptEnding, StopReply,
};
use hegel::generators as gs;
use switchboard_approval_holder::waiting_request::{ProviderReply, WriterOutcome};
use switchboard_run_gate::{CallAttempt, DialAttempt};

use super::fixtures::{GateEvent, RESPONDER, authority};

mod capacity_history;
mod history_model;
mod product_adapter;

use history_model::{HistoryFacts, Key, LOST, Link, Observation, STOP, WaitInput};
use product_adapter::Product;

fn ending(request: &Raise, alternate: bool) -> DeliverEndingRequest {
    let value = if alternate {
        Ending::Cancelled {
            reason: CancelReason::RequesterGone {},
        }
    } else {
        Ending::TimedOut {}
    };
    DeliverEndingRequest::from_raise(request, value).unwrap()
}

fn assert_observations(actual: &Product, model: &HistoryFacts) {
    let ready = model.dial.as_ref().filter(|_| model.ready);
    assert_eq!(actual.gate.ready_link(), ready);
    assert_eq!(actual.wait.holds_place(), !model.closed());
    assert_eq!(
        actual.wait.may_be_forgotten(),
        model.closed() && model.raise.is_none() && model.stop.is_none()
    );
    assert_eq!(
        actual.wait.has_pending_calls(),
        model.raise.is_some() || model.stop.is_some()
    );
    assert_eq!(
        actual.wait.claimed_reply(),
        model.selected.as_ref().map(|reply| (&RESPONDER, reply))
    );
}

#[hegel::test(test_cases = 300)]
fn generated_gate_and_wait_histories_match_the_independent_facts(case: hegel::TestCase) {
    capacity_history::check(false);
    capacity_history::check(true);
    for earlier_answer_lost in [false, true] {
        check_exposure_history(earlier_answer_lost);
    }
    let (mut actual, mut model) = registered_history();
    let request = model.request();
    let first = WaitInput::Publish(CallAttempt::new(2));
    assert_eq!(
        actual.wait(&first),
        model.wait(&first),
        "initial publication"
    );
    exercise_generated_steps(case, &mut actual, &mut model, &request);
}

fn registered_history() -> (Product, HistoryFacts) {
    let mut model = HistoryFacts::default();
    let mut actual = Product::new(model.request());
    let initial = Link {
        connection: 1,
        dial: DialAttempt::new(1),
    };
    let registration = Key {
        link: initial.clone(),
        attempt: CallAttempt::new(1),
    };
    for event in [
        GateEvent::DialStarted {
            link: initial.clone(),
        },
        GateEvent::Welcome {
            authority: authority(),
            link: initial,
        },
        GateEvent::PublishRegistration {
            call: registration.clone(),
        },
        GateEvent::RegistrationReply {
            call: registration,
            reply: RegisterRunReply::Registered {},
        },
    ] {
        assert_eq!(actual.gate(event.clone()), model.gate(&event), "{event:?}");
        assert_observations(&actual, &model);
    }
    (actual, model)
}

fn check_exposure_history(earlier_answer_lost: bool) {
    let (mut actual, mut model) = registered_history();
    let mut inputs = vec![WaitInput::Publish(CallAttempt::new(2))];
    if earlier_answer_lost {
        inputs.push(WaitInput::AnswerLost(super::fixtures::call(1, 2)));
        inputs.push(WaitInput::Publish(CallAttempt::new(3)));
    }
    inputs.push(WaitInput::NotReached(super::fixtures::call(
        1,
        if earlier_answer_lost { 3 } else { 2 },
    )));
    inputs.push(WaitInput::ProviderWithdrew(RESPONDER));
    for input in inputs {
        assert_eq!(actual.wait(&input), model.wait(&input), "{input:?}");
        assert_observations(&actual, &model);
    }
    let publish = WaitInput::Publish(CallAttempt::new(4));
    let expected = model.wait(&publish);
    assert_eq!(expected.is_some(), earlier_answer_lost);
    assert_eq!(
        actual.wait(&publish),
        expected,
        "stop eligibility after an unseen Raise"
    );
    assert_observations(&actual, &model);
}

fn exercise_generated_steps(
    case: hegel::TestCase,
    actual: &mut Product,
    model: &mut HistoryFacts,
    request: &Raise,
) {
    let steps = case.draw(gs::integers::<u8>().min_value(6).max_value(48));
    for step in 0..steps {
        let event = case.draw(gs::integers::<u8>().max_value(24));
        let exact = case.draw(gs::booleans());
        let alternate = case.draw(gs::booleans());
        let serial = u64::from(step) + 3;
        let stale_link = Link {
            connection: 1,
            dial: DialAttempt::new(0),
        };
        let link = model.dial.clone().filter(|_| exact).unwrap_or(stale_link);
        let missed = Key {
            link: link.clone(),
            attempt: CallAttempt::new(0),
        };
        let new_call = Key {
            link: link.clone(),
            attempt: CallAttempt::new(serial),
        };
        let key = |current: &Option<Key>| {
            current
                .clone()
                .filter(|_| exact)
                .unwrap_or_else(|| missed.clone())
        };
        let gate_event = match event {
            0 => Some(GateEvent::DialStarted {
                link: Link {
                    connection: 1,
                    dial: DialAttempt::new(serial),
                },
            }),
            1 => Some(GateEvent::Welcome {
                authority: authority(),
                link: link.clone(),
            }),
            2 => Some(GateEvent::PublishRegistration {
                call: new_call.clone(),
            }),
            3 => Some(GateEvent::RegistrationReply {
                call: key(&model.registration),
                reply: if alternate {
                    RegisterRunReply::RunNotRegistered {}
                } else {
                    RegisterRunReply::Registered {}
                },
            }),
            4 => Some(GateEvent::RegistrationFailed {
                call: key(&model.registration),
            }),
            5 => Some(GateEvent::ConnectionLost { link: link.clone() }),
            6 if alternate => Some(GateEvent::AuthenticatedEnrollmentEnded {
                enrollment: if exact { 1 } else { 2 },
            }),
            _ => None,
        };
        if let Some(event) = gate_event {
            assert_eq!(
                actual.gate(event.clone()),
                model.gate(&event),
                "history step {step}: {event:?}"
            );
        } else {
            let reply = model.selected.clone().filter(|_| exact).unwrap_or_else(|| {
                ProviderReply::CentralEnding(ending(request, alternate).ending().clone())
            });
            let responder = if alternate { RESPONDER } else { 2 };
            let input = match event {
                7 => WaitInput::Publish(CallAttempt::new(serial)),
                8 => WaitInput::Raise {
                    key: key(&model.raise),
                    reply: RaiseReply::Receipt {
                        receipt: RaiseReceipt {
                            request_id: request.request_id().clone(),
                            window: "2026-11-22T17:00:00Z"
                                .parse()
                                .map(approval_request_protocol::ApprovalWindow::from_first_save)
                                .unwrap()
                                .unwrap(),
                        },
                    },
                },
                9 => WaitInput::Raise {
                    key: key(&model.raise),
                    reply: RaiseReply::AuthorityRefused {
                        refusal: if alternate {
                            RunRefusal::RunRetired {}
                        } else {
                            RunRefusal::RunNotRegistered {}
                        },
                    },
                },
                10 => WaitInput::Stop {
                    key: key(&model.stop),
                    reply: if alternate {
                        StopReply::NotVisible {}
                    } else {
                        StopReply::Stands {
                            ending: StopReceiptEnding::TimedOut {},
                        }
                    },
                },
                11 => WaitInput::Stop {
                    key: key(&model.stop),
                    reply: StopReply::AuthorityRefused {
                        refusal: if alternate {
                            RunRefusal::EnrollmentEnded {}
                        } else {
                            RunRefusal::RunNotRegistered {}
                        },
                    },
                },
                12 => {
                    WaitInput::AnswerLost(key(if alternate { &model.raise } else { &model.stop }))
                }
                13 | 14 => WaitInput::Ending {
                    link,
                    request: ending(request, alternate),
                },
                15 => WaitInput::LocalStop(if alternate { LOST } else { STOP }),
                16 => WaitInput::Permit { responder, reply },
                17 => WaitInput::Start { responder, reply },
                18 => WaitInput::Withdraw,
                19 => WaitInput::Finish(if alternate {
                    WriterOutcome::OutcomeUnknown
                } else {
                    WriterOutcome::WriteReturned
                }),
                20 => WaitInput::Permit {
                    responder: RESPONDER,
                    reply,
                },
                21 => WaitInput::Start {
                    responder: RESPONDER,
                    reply,
                },
                22 => WaitInput::ProviderWithdrew(responder),
                23 => {
                    WaitInput::NotReached(key(if alternate { &model.raise } else { &model.stop }))
                }
                24 => WaitInput::Raise {
                    key: key(&model.raise),
                    reply: RaiseReply::TooManyOutstanding {},
                },
                _ => WaitInput::Publish(CallAttempt::new(serial)),
            };
            assert_eq!(
                actual.wait(&input),
                model.wait(&input),
                "history step {step}: {input:?}"
            );
        }
        assert_observations(actual, model);
    }
}
