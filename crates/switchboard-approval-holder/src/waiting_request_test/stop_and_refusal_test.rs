//! Stops owed to Central, erased Raises, terminal refusals and the declared transition
//! matrix, driven through the same fixtures as the custody cases.

use super::*;

#[test]
fn erased_raise_with_a_pending_stop_preserves_the_selected_local_reply() {
    let mut state = published();
    let frozen = raise();
    assert!(
        apply(
            &mut state,
            Event::LocalStop {
                cause: HolderStopCause::TurnStopped
            },
        )
        .is_empty()
    );
    assert!(matches!(
        state.central,
        super::super::CentralDuty::AwaitingRaiseDisposition { .. }
    ));

    let effects = apply(
        &mut state,
        Event::AttemptSettled {
            call: call(1, 1),
            disposition: LinkAttemptDisposition::Answered(LinkCallAnswer::Raise(
                RaiseReply::AlreadyEnded {
                    marker: ErasedApprovalMarker {
                        request_id: frozen.request_id().clone(),
                        router_run: frozen.router_run().clone(),
                        ending: StopReceiptEnding::TimedOut {},
                    },
                },
            )),
        },
    );

    assert!(effects.is_empty());
    assert!(matches!(state.central, super::super::CentralDuty::Refusing));
    assert_eq!(
        state.claimed_reply(),
        Some((
            &RESPONDER,
            &ProviderReply::LocalNegative(LocalNegative::Stopped(STOP_CAUSE))
        ))
    );
    assert_eq!(
        transition(&state, publish(1, 2)),
        Err(TransitionError::Stale)
    );
}

#[test]
fn erasure_marker_must_match_the_in_flight_raise_and_run() {
    let state = published();
    let frozen = raise();
    let request_id = frozen.request_id().clone();
    let router_run = frozen.router_run().clone();
    let different_id = "01890f2e-7b4c-7cc0-98c4-000000000009";
    for marker in [
        ErasedApprovalMarker {
            request_id: different_id.parse().unwrap(),
            router_run,
            ending: StopReceiptEnding::TimedOut {},
        },
        ErasedApprovalMarker {
            request_id,
            router_run: different_id.parse().unwrap(),
            ending: StopReceiptEnding::TimedOut {},
        },
    ] {
        let event = Event::AttemptSettled {
            call: call(1, 1),
            disposition: LinkAttemptDisposition::Answered(LinkCallAnswer::Raise(
                RaiseReply::AlreadyEnded { marker },
            )),
        };
        assert_eq!(
            transition(&state, event),
            Err(TransitionError::Domain(
                super::super::WaitRefusal::ErasureMarkerForDifferentRequestOrRun,
            )),
        );
    }
}

#[test]
fn capacity_and_other_terminal_refusals_use_the_same_one_time_writer() {
    for (reply, refusal) in [
        (
            RaiseReply::TooManyOutstanding {},
            RaiseRefusal::TooManyOutstanding,
        ),
        (RaiseReply::AlreadyStopped {}, RaiseRefusal::AlreadyStopped),
        (
            RaiseReply::AlreadyEnded {
                marker: ErasedApprovalMarker {
                    request_id: raise().request_id().clone(),
                    router_run: raise().router_run().clone(),
                    ending: StopReceiptEnding::TimedOut {},
                },
            },
            RaiseRefusal::AlreadyEnded(StopReceiptEnding::TimedOut {}),
        ),
        (RaiseReply::ContentsDiffer {}, RaiseRefusal::ContentsDiffer),
        (RaiseReply::SessionEnded {}, RaiseRefusal::SessionEnded),
    ] {
        let mut state = published();
        apply(
            &mut state,
            Event::AttemptSettled {
                call: call(1, 1),
                disposition: LinkAttemptDisposition::Answered(LinkCallAnswer::Raise(reply)),
            },
        );
        let negative = ProviderReply::LocalNegative(LocalNegative::RaiseRefused(refusal));
        assert_eq!(
            state.claimed_reply(),
            Some((&RESPONDER, &negative)),
            "a capacity refusal must claim the same responder as every terminal refusal"
        );
        assert_eq!(
            transition(&state, publish(1, 1)),
            Err(TransitionError::Stale)
        );
        permit(&mut state, &negative);
        assert_eq!(
            apply(&mut state, start(&negative)),
            [Effect::Submit {
                responder: RESPONDER,
                reply: negative
            }]
        );
        apply(&mut state, finish(WriterOutcome::WriteReturned));
        assert!(!state.holds_place());
    }
    let mut state = State::unbound(RESPONDER);
    let negative = ProviderReply::LocalNegative(LocalNegative::SessionNotBound);
    assert_eq!(state.claimed_reply(), Some((&RESPONDER, &negative)));
    assert_eq!(
        transition(&state, publish(1, 1)),
        Err(TransitionError::Stale)
    );
    permit(&mut state, &negative);
    assert_eq!(
        apply(&mut state, start(&negative)),
        [Effect::Submit {
            responder: RESPONDER,
            reply: negative
        }]
    );
    apply(&mut state, finish(WriterOutcome::WriteReturned));
    assert!(!state.holds_place());
}

#[test]
fn owed_stop_is_exact_after_local_write_lost_reply_and_reconnect() {
    let mut state = published();
    let frozen = raise();
    let stop = StopRequest::Provider {
        request_id: frozen.request_id().clone(),
        router_run: frozen.router_run().clone(),
        contents_digest: frozen.contents_digest().unwrap(),
        cause: STOP_CAUSE,
    };
    apply(
        &mut state,
        Event::LocalStop {
            cause: HolderStopCause::TurnStopped,
        },
    );
    let offered = DeliverEndingRequest::from_raise(&frozen, Ending::TimedOut {}).unwrap();
    assert_eq!(
        apply(&mut state, deliver(offered)),
        [ending_reply(DeliverEndingReply::StopOwed {})]
    );
    assert_eq!(
        apply(&mut state, publish(1, 2)),
        [Effect::Stop {
            call: call(1, 2),
            authority: authority(),
            request: stop.clone()
        }]
    );
    let local = ProviderReply::LocalNegative(LocalNegative::Stopped(STOP_CAUSE));
    permit(&mut state, &local);
    apply(&mut state, start(&local));
    apply(&mut state, finish(WriterOutcome::WriteReturned));
    assert!(
        state.holds_place(),
        "provider completion cannot clear the exact Stop debt"
    );

    apply(
        &mut state,
        Event::ConnectionRetired {
            link: call(1, 2).link,
        },
    );
    assert_eq!(
        apply(&mut state, publish(2, 3)),
        [Effect::Stop {
            call: call(2, 3),
            authority: authority(),
            request: stop
        }]
    );
    let authoritative = StopReply::Stands {
        ending: StopReceiptEnding::TimedOut {},
    };
    assert_eq!(
        Wait::transition(
            &state,
            Event::AttemptSettled {
                call: call(1, 2),
                disposition: LinkAttemptDisposition::Answered(LinkCallAnswer::Stop(
                    authoritative.clone()
                ))
            }
        ),
        Err(TransitionError::Stale)
    );
    assert_eq!(
        apply(
            &mut state,
            Event::AttemptSettled {
                call: call(2, 3),
                disposition: LinkAttemptDisposition::Answered(LinkCallAnswer::Stop(authoritative))
            }
        ),
        [Effect::StopReconciled(StopReceiptEnding::TimedOut {})]
    );
    assert!(!state.holds_place());
}

#[test]
fn wait_transition_matrix_reaches_exactly_its_declared_edges() {
    use approval_request_protocol::{ApprovalWindow, RaiseReceipt, RunRefusal};
    use state_machine_core::check_declared_transitions;

    let ending = DeliverEndingRequest::from_raise(&raise(), Ending::TimedOut {}).unwrap();
    let mut events = vec![
        publish(1, 1),
        publish(1, 2),
        publish(2, 3),
        deliver(ending.clone()),
        Input::UnderGate {
            gate: ready_gate(2),
            event: GateWaitEvent::DeliverEnding {
                request: ending.clone(),
                authority: authority(),
                link: call(1, 0).link,
            },
        },
        Event::LocalStop {
            cause: HolderStopCause::TurnStopped,
        }
        .into(),
        Event::LocalStop {
            cause: HolderStopCause::ProviderConnectionLost,
        }
        .into(),
        Event::ProviderWithdrew {
            responder: RESPONDER,
        }
        .into(),
        Event::CapabilityWithdrawn {
            responder: RESPONDER,
        }
        .into(),
        finish(WriterOutcome::WriteReturned).into(),
        Event::AuthorityEnded.into(),
    ];
    for key in [call(1, 1), call(1, 2), call(2, 3)] {
        for reply in [
            RaiseReply::Receipt {
                receipt: RaiseReceipt {
                    request_id: raise().request_id().clone(),
                    window: ApprovalWindow::from_first_save(
                        "2026-11-22T17:00:00Z".parse().unwrap(),
                    )
                    .unwrap(),
                },
            },
            RaiseReply::TooManyOutstanding {},
            RaiseReply::AuthorityRefused {
                refusal: RunRefusal::RunRetired {},
            },
        ] {
            events.push(
                Event::AttemptSettled {
                    call: key.clone(),
                    disposition: LinkAttemptDisposition::Answered(LinkCallAnswer::Raise(reply)),
                }
                .into(),
            );
        }
        for reply in [
            StopReply::Stands {
                ending: StopReceiptEnding::TimedOut {},
            },
            StopReply::NotVisible {},
            StopReply::AuthorityRefused {
                refusal: RunRefusal::RunNotRegistered {},
            },
        ] {
            events.push(
                Event::AttemptSettled {
                    call: key.clone(),
                    disposition: LinkAttemptDisposition::Answered(LinkCallAnswer::Stop(reply)),
                }
                .into(),
            );
        }
        for disposition in [
            LinkAttemptDisposition::AnswerLost,
            LinkAttemptDisposition::NotReached,
        ] {
            events.push(
                Event::AttemptSettled {
                    call: key.clone(),
                    disposition,
                }
                .into(),
            );
        }
        events.push(Event::ConnectionRetired { link: key.link }.into());
    }
    for reply in [
        ProviderReply::CentralEnding(ending.ending().clone()),
        ProviderReply::LocalNegative(LocalNegative::Stopped(STOP_CAUSE)),
        ProviderReply::LocalNegative(LocalNegative::HolderAtCapacity),
        ProviderReply::LocalNegative(LocalNegative::RaiseRefused(
            RaiseRefusal::TooManyOutstanding,
        )),
    ] {
        events.push(
            Event::TakeFinalPermit {
                responder: RESPONDER,
                reply: reply.clone(),
            }
            .into(),
        );
        events.push(start(&reply).into());
    }

    let mut states = vec![bound(), State::at_capacity(RESPONDER)];
    let mut index = 0;
    while index < states.len() {
        for event in &events {
            if let Ok((next, _)) = transition(&states[index], event.clone())
                && !states.contains(&next)
            {
                states.push(next);
            }
        }
        index += 1;
    }
    let cases = states.into_iter().flat_map(|state| {
        events
            .iter()
            .cloned()
            .map(move |event| (state.clone(), event))
    });
    let (under_gate, local): (Vec<_>, Vec<_>) =
        cases.partition(|(_, input)| matches!(input, Input::UnderGate { .. }));
    let apply = |state: &State, input| transition(state, input).ok().map(|(next, _)| next);
    check_declared_transitions(local, Wait::transitions(), apply).unwrap();
    check_declared_transitions(under_gate, GateWaitEvent::<u8, u8>::transitions(), apply).unwrap();
}
