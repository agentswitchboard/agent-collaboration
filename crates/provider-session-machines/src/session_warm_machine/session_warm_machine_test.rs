use super::*;
use state_machine_core::check_state_machine_transitions;
fn at(seconds: u32) -> WarmInstant {
    WarmInstant::new(
        MonotonicInstant::ZERO.after(Duration::from_secs(seconds.into())),
        i64::from(seconds) * 1000,
    )
}
fn input() -> InputId {
    InputId::new("ping".to_owned()).unwrap()
}
fn cadence(max_pings: u32) -> WarmCadence {
    WarmCadence {
        every: Duration::from_secs(60),
        max_pings,
    }
}
fn ended(seconds: u32, usage: Option<TurnTokenUsage>) -> Event {
    Event::TurnEnded {
        at: at(seconds),
        now: at(seconds),
        usage,
    }
}
fn start() -> Event {
    Event::TurnStarted {
        input: Some(input()),
    }
}
fn fire(epoch: u64, seconds: u32) -> Event {
    Event::TimerFired {
        epoch,
        now: at(seconds),
        input: input(),
    }
}
fn anchor() -> IdleAnchor {
    IdleAnchor {
        last_real_end: at(0),
        last_turn_end: at(0),
        pings_sent: 0,
    }
}

#[test]
fn all_declared_edges_are_reachable() {
    let mut states = Vec::new();
    let anchor = anchor();
    for policy in [
        PolicySlot::Enabled(cadence(3)),
        PolicySlot::Disabled,
        PolicySlot::Stale,
        PolicySlot::Fixed(cadence(1)),
    ] {
        for phase in [
            Phase::Cold {
                reason: Reason::NeverRan,
                anchor: None,
            },
            Phase::Cold {
                reason: Reason::PolicyDisabled,
                anchor: Some(anchor),
            },
            Phase::ResolvingPolicy {
                anchor,
                refresh_queued: false,
            },
            Phase::ResolvingPolicy {
                anchor,
                refresh_queued: true,
            },
            Phase::Busy {
                turn: ActiveTurn::Real,
            },
            Phase::SubmittingWarm {
                input: input(),
                quiet_duration: Duration::from_secs(60),
                anchor,
            },
            Phase::Armed {
                deadline: at(60).mono,
                anchor,
            },
        ] {
            states.push(SessionWarm {
                policy,
                phase,
                epoch: 1,
                pending: Vec::new(),
            });
        }
    }
    let mut with_pending = states.clone();
    for state in &mut with_pending {
        state
            .pending
            .push((input(), Duration::from_secs(60), anchor));
    }
    states.extend(with_pending);
    let events = [
        start(),
        ended(1, None),
        fire(1, 1),
        fire(1, 60),
        fire(1, 100),
        Event::SessionGone,
        Event::PolicyInvalidated,
        Event::InputJoined { input: input() },
        Event::WarmRefused { input: input() },
        Event::HistoryRestored {
            anchor,
            stopped: None,
            now: at(0),
        },
        Event::PolicyResolved {
            epoch: 1,
            resolved: Some(Some(cadence(2))),
            now: at(0),
        },
        Event::PolicyResolved {
            epoch: 1,
            resolved: Some(None),
            now: at(0),
        },
    ];
    let cases = states.into_iter().flat_map(|state| {
        events
            .clone()
            .into_iter()
            .map(move |event| (state.clone(), event))
    });
    assert_eq!(
        check_state_machine_transitions::<SessionWarmMachine>(cases),
        Ok(())
    );
}

#[hegel::test]
fn only_real_turns_renew_a_stopped_chain(case: hegel::TestCase) {
    use hegel::generators as gs;
    let budget = u32::from(case.draw(gs::integers::<u8>().min_value(1).max_value(6)));
    let mut state = SessionWarm::new(PolicySlot::Fixed(cadence(budget)));
    let mut sent = 0;
    let mut stopped = true;
    let mut now = 0;
    for _ in 0..case.draw(gs::integers::<u8>().min_value(4).max_value(50)) {
        let action = case.draw(gs::integers::<u8>().max_value(9));
        if action == 0 || now == 0 {
            state.apply(Event::TurnStarted { input: None });
            state.apply(ended(now, None));
            sent = 0;
            stopped = false;
        }
        if action == 1 {
            state.apply(Event::SessionGone);
            stopped = true;
        }
        now += 60;
        assert!(
            state
                .apply(fire(state.epoch.wrapping_add(1), now))
                .is_empty()
        );
        let late = action == 2;
        if late {
            now += 16
        }
        let effects = state.apply(fire(state.epoch, now));
        stopped |= late;
        let submitted = effects
            .iter()
            .any(|effect| matches!(effect, Effect::SubmitWarm { .. }));
        assert_eq!(submitted, !stopped);
        if !submitted {
            continue;
        }
        state.apply(start());
        if action == 3 {
            state.apply(Event::InputJoined {
                input: InputId::new("human").unwrap(),
            });
            assert!(
                !state
                    .apply(ended(now, None))
                    .iter()
                    .any(|effect| matches!(effect, Effect::RecordWarmPingMetric(_)))
            );
            sent = 0;
            continue;
        }
        sent += 1;
        let usage = TurnTokenUsage {
            cached_read_tokens: Some(if action == 4 { 3 } else { 4 }),
            input_tokens: Some(2),
            cache_write_tokens: Some(2),
            output_tokens: None,
        };
        let effects = state.apply(ended(now, Some(usage)));
        let records = effects
            .iter()
            .filter_map(|effect| {
                if let Effect::RecordWarmPingMetric(record) = effect {
                    Some(record)
                } else {
                    None
                }
            })
            .collect::<Vec<_>>();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].ping_index, sent);
        assert!(sent <= budget);
        stopped = sent == budget || action == 4;
        assert_eq!(
            records[0].outcome,
            if action == 4 {
                WarmPingOutcome::Miss
            } else {
                WarmPingOutcome::Hit
            }
        );
        if action == 5 {
            let Phase::Armed { anchor, .. } = state.phase else {
                continue;
            };
            state = SessionWarm::new(state.policy);
            state.apply(Event::HistoryRestored {
                anchor,
                stopped: None,
                now: at(now),
            });
        }
    }
}

#[test]
fn restored_ping_uses_actual_completion_even_after_hours_and_honors_stops() {
    let cadence = WarmCadence {
        every: Duration::from_secs(7200),
        max_pings: 3,
    };
    for stopped in [
        None,
        Some(Reason::CacheMissed),
        Some(Reason::LatePingDropped),
        Some(Reason::PingBudgetExhausted { pings_sent: 3 }),
    ] {
        let mut machine = SessionWarm::new(PolicySlot::Fixed(cadence));
        let previous = if matches!(stopped, Some(Reason::PingBudgetExhausted { .. })) {
            3
        } else {
            2
        };
        let anchor = IdleAnchor {
            last_real_end: at(0),
            last_turn_end: at(14500),
            pings_sent: previous,
        };
        machine.apply(Event::HistoryRestored {
            anchor,
            stopped,
            now: at(17000),
        });
        let early = machine.apply(fire(machine.epoch, 21699));
        assert!(
            !early
                .iter()
                .any(|effect| matches!(effect, Effect::SubmitWarm { .. }))
        );
        let due = machine.apply(fire(machine.epoch, 21700));
        assert_eq!(
            due.iter().any(|effect| matches!(
                effect,
                Effect::SubmitWarm {
                    previous_pings: 2,
                    ..
                }
            )),
            stopped.is_none()
        );
    }
}

#[test]
fn policy_refresh_preserves_admitted_input_and_coalesces_followup() {
    let mut machine = SessionWarm::new(PolicySlot::Enabled(cadence(2)));
    machine.apply(start());
    machine.apply(ended(0, None));
    machine.apply(fire(machine.epoch, 60));
    let refresh = machine.apply(Event::PolicyInvalidated);
    assert!(refresh.contains(&Effect::Disarm));
    assert!(refresh.contains(&Effect::ResolvePolicy {
        epoch: machine.epoch
    }));
    let epoch = machine.epoch;
    machine.apply(Event::PolicyInvalidated);
    let follow = machine.apply(Event::PolicyResolved {
        epoch,
        resolved: Some(Some(cadence(3))),
        now: at(61),
    });
    assert_eq!(
        follow,
        [Effect::ResolvePolicy {
            epoch: machine.epoch
        }]
    );
    assert_ne!(machine.epoch, epoch);
    machine.apply(start());
    let effects = machine.apply(ended(62, None));
    assert!(effects.iter().any(|e|matches!(e,Effect::RecordWarmPingMetric(record) if record.ping_index==1 && record.outcome==WarmPingOutcome::Unknown)));
    assert!(
        machine
            .apply(Event::PolicyResolved {
                epoch,
                resolved: Some(Some(cadence(3))),
                now: at(62)
            })
            .is_empty()
    );
}

#[test]
fn unresolved_invalidation_never_uses_an_earlier_cadence() {
    for busy in [false, true] {
        let mut machine = SessionWarm::new(PolicySlot::Enabled(cadence(3)));
        machine.apply(start());
        if busy {
            machine.apply(Event::PolicyInvalidated);
        }
        machine.apply(ended(0, None));
        if !busy {
            machine.apply(Event::PolicyInvalidated);
        }
        machine.apply(Event::PolicyResolved {
            epoch: machine.epoch,
            resolved: None,
            now: at(1),
        });
        assert!(matches!(
            machine.phase,
            Phase::Cold {
                reason: Reason::PolicyStale,
                ..
            }
        ));
        assert!(machine.apply(fire(machine.epoch, 60)).is_empty());
        machine.apply(Event::PolicyInvalidated);
        machine.apply(Event::PolicyResolved {
            epoch: machine.epoch,
            resolved: Some(None),
            now: at(1),
        });
        assert!(matches!(
            machine.phase,
            Phase::Cold {
                reason: Reason::PolicyDisabled,
                ..
            }
        ));
        machine.apply(Event::PolicyInvalidated);
        machine.apply(Event::PolicyResolved {
            epoch: machine.epoch,
            resolved: Some(Some(cadence(1))),
            now: at(10),
        });
        assert!(matches!(machine.phase,Phase::Armed{deadline,..} if deadline==at(60).mono));
    }
}

#[test]
fn only_late_timers_are_dropped_when_wall_and_monotonic_time_diverge() {
    for (mono, utc, expected) in [
        (60, 60, true),
        (60, 75, true),
        (60, 76, false),
        (60, 0, true),
        (0, 76, false),
    ] {
        let mut machine = SessionWarm::new(PolicySlot::Fixed(cadence(3)));
        machine.apply(start());
        machine.apply(ended(0, None));
        let effects = machine.apply(Event::TimerFired {
            epoch: machine.epoch,
            input: input(),
            now: WarmInstant::new(at(mono).mono, at(utc).utc_ms),
        });
        assert_eq!(
            effects
                .iter()
                .any(|e| matches!(e, Effect::SubmitWarm { .. })),
            expected
        );
    }
}
