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

fn managed_chain(max_pings: u32) -> SessionWarm {
    let mut machine = SessionWarm::new(PolicySlot::Unresolved {
        fallback: Some(cadence(max_pings)),
    });
    machine.apply(Event::TurnStarted { input: None });
    machine.apply(ended(0, None));
    machine.apply(Event::PolicyResolved {
        epoch: machine.epoch,
        resolved: Some(Some(cadence(max_pings))),
        now: at(0),
    });
    machine
}

#[test]
fn pending_submission_spends_the_last_slot_during_policy_refresh() {
    for limit in [1, 2] {
        let mut machine = managed_chain(limit);
        let first = machine.apply(fire(machine.epoch, 60));
        assert_eq!(
            first,
            [Effect::SubmitWarm {
                input: input(),
                previous_pings: 0
            }]
        );
        machine.apply(Event::PolicyInvalidated);
        let refresh = machine.apply(Event::PolicyResolved {
            epoch: machine.epoch,
            resolved: Some(Some(cadence(limit))),
            now: at(60),
        });
        if limit == 1 {
            assert_eq!(
                refresh,
                [Effect::Disarm],
                "a pending ping already occupies the only slot"
            );
            assert!(matches!(
                machine.phase,
                Phase::Cold {
                    reason: Reason::PingBudgetExhausted { pings_sent: 0 },
                    ..
                }
            ));
        }
        let second = machine.apply(Event::TimerFired {
            epoch: machine.epoch,
            input: InputId::new("second").unwrap(),
            now: at(60),
        });
        assert!(
            !second
                .iter()
                .any(|effect| matches!(effect, Effect::SubmitWarm { .. })),
            "a pending ping cannot overlap another submission"
        );
        if limit == 2 {
            assert!(matches!(
                machine.phase,
                Phase::Cold {
                    reason: Reason::WarmRefused,
                    ..
                }
            ));
        }
    }
}

#[test]
fn fire_rechecks_pending_spend_even_if_the_timer_is_already_armed() {
    let mut machine = managed_chain(2);
    let prior = IdleAnchor {
        pings_sent: 1,
        ..anchor()
    };
    machine.phase = Phase::Armed {
        deadline: at(60).mono,
        anchor: prior,
    };
    machine
        .pending
        .push((input(), Duration::from_secs(60), prior));
    let effects = machine.apply(fire(machine.epoch, 60));
    assert_eq!(effects, [Effect::Disarm]);
    assert!(matches!(
        machine.phase,
        Phase::Cold {
            reason: Reason::PingBudgetExhausted { pings_sent: 1 },
            ..
        }
    ));
}

#[test]
fn late_timer_disarms_without_a_dead_history_write() {
    let mut machine = managed_chain(1);
    assert_eq!(machine.apply(fire(machine.epoch, 76)), [Effect::Disarm]);
    assert!(matches!(
        machine.phase,
        Phase::Cold {
            reason: Reason::LatePingDropped,
            ..
        }
    ));
}

#[derive(Clone, Copy, Debug)]
enum ManagedAction {
    RealStart,
    WarmStart,
    EndUnknown,
    EndHit,
    EndMiss,
    Invalidate,
    Enable,
    Disable,
    UnavailableUnconfirmed,
    Fire,
    LateFire,
    Refuse,
    Steer,
    Restore,
    Gone,
}

impl ManagedAction {
    const ALL: [Self; 15] = [
        Self::RealStart,
        Self::WarmStart,
        Self::EndUnknown,
        Self::EndHit,
        Self::EndMiss,
        Self::Invalidate,
        Self::Enable,
        Self::Disable,
        Self::UnavailableUnconfirmed,
        Self::Fire,
        Self::LateFire,
        Self::Refuse,
        Self::Steer,
        Self::Restore,
        Self::Gone,
    ];
}

#[hegel::test(test_cases = 256)]
fn managed_policy_changes_never_double_spend_or_restart_a_stopped_chain(case: hegel::TestCase) {
    use ManagedAction as Action;
    use hegel::generators as gs;
    let limit = case.draw(gs::integers::<u32>().min_value(1).max_value(4));
    let mut machine = SessionWarm::new(PolicySlot::Unresolved {
        fallback: Some(cadence(limit)),
    });
    let mut now = 0;
    let mut outstanding: Option<InputId> = None;
    let mut completed = 0u32;
    let mut stopped = false;
    let mut active = None;
    // Exercise a pending admission on both the last slot and a larger budget.
    let race = [
        Action::RealStart,
        Action::EndUnknown,
        Action::Enable,
        Action::Fire,
        Action::Invalidate,
        Action::Enable,
        Action::Fire,
    ];
    let prefix = if case.draw(gs::booleans()) {
        race.as_slice()
    } else {
        &[]
    };
    let steps = case.draw(gs::integers::<usize>().min_value(15).max_value(80));
    for step in 0..steps {
        let action = prefix
            .get(step)
            .copied()
            .unwrap_or_else(|| case.draw(gs::sampled_from(Action::ALL.to_vec())));
        let epoch = machine.epoch;
        let event = match action {
            Action::RealStart => Event::TurnStarted { input: None },
            Action::WarmStart => Event::TurnStarted {
                input: outstanding.clone(),
            },
            Action::EndUnknown => ended(now, None),
            Action::EndHit | Action::EndMiss => ended(
                now,
                Some(TurnTokenUsage {
                    cached_read_tokens: Some(if matches!(action, Action::EndHit) {
                        90
                    } else {
                        0
                    }),
                    input_tokens: Some(10),
                    ..Default::default()
                }),
            ),
            Action::Enable => Event::PolicyResolved {
                epoch,
                now: at(now),
                resolved: Some(Some(cadence(if step < prefix.len() {
                    limit
                } else {
                    case.draw(gs::integers::<u32>().min_value(1).max_value(4))
                }))),
            },
            Action::Disable => Event::PolicyResolved {
                epoch,
                resolved: Some(None),
                now: at(now),
            },
            // The runtime supplies None for a lookup without a confirmed answer.
            Action::UnavailableUnconfirmed => Event::PolicyResolved {
                epoch,
                resolved: None,
                now: at(now),
            },
            Action::Fire | Action::LateFire => {
                if step >= prefix.len() || step == 3 {
                    now += if matches!(action, Action::LateFire) {
                        76
                    } else {
                        60
                    };
                }
                Event::TimerFired {
                    epoch,
                    now: at(now),
                    input: InputId::new(format!("ping-{step}")).unwrap(),
                }
            }
            Action::Invalidate => Event::PolicyInvalidated,
            Action::Refuse => Event::WarmRefused {
                input: outstanding.clone().unwrap_or_else(input),
            },
            Action::Steer => Event::InputJoined {
                input: InputId::new("real-steer").unwrap(),
            },
            Action::Gone => Event::SessionGone,
            Action::Restore => Event::HistoryRestored {
                anchor: IdleAnchor {
                    last_turn_end: at(now),
                    pings_sent: completed,
                    ..anchor()
                },
                stopped: stopped.then_some(Reason::CacheMissed),
                now: at(now),
            },
        };
        let Ok((next, effects)) = SessionWarmMachine::transition(&machine, event.clone()) else {
            continue;
        };
        match event {
            Event::TurnStarted { input: started } => {
                let warm = outstanding.is_some() && outstanding == started;
                if warm || matches!(machine.phase, Phase::SubmittingWarm { .. }) {
                    outstanding = None;
                }
                active = Some(warm);
            }
            Event::TurnEnded { .. } => {
                if active.take().unwrap() {
                    completed += 1;
                    stopped |= matches!(action, Action::EndMiss);
                } else {
                    completed = 0;
                    stopped = false;
                }
            }
            Event::InputJoined { .. } => active = Some(false),
            Event::SessionGone => {
                stopped = true;
                active = None;
                outstanding = None;
            }
            Event::WarmRefused { .. } => outstanding = None,
            Event::HistoryRestored { .. }
            | Event::PolicyInvalidated
            | Event::PolicyResolved { .. }
            | Event::TimerFired { .. } => {}
        }
        for effect in effects {
            if let Effect::SubmitWarm {
                input,
                previous_pings,
            } = effect
            {
                let effective = machine
                    .policy
                    .cadence()
                    .expect("no submission while stale or disabled");
                assert!(!stopped, "a real turn must renew a stopped chain");
                assert!(
                    outstanding.is_none(),
                    "submission overlaps an outstanding ping"
                );
                assert_eq!(previous_pings, completed);
                assert!(
                    completed < effective.max_pings,
                    "no slot for a new in-flight ping"
                );
                outstanding = Some(input);
            }
        }
        stopped |= matches!(
            next.phase,
            Phase::Cold {
                reason: Reason::CacheMissed
                    | Reason::LatePingDropped
                    | Reason::PingBudgetExhausted { .. },
                ..
            }
        );
        machine = next;
    }
}
