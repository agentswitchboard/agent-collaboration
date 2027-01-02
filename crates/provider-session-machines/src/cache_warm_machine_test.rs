use super::*;
use state_machine_core::check_state_machine_transitions;

fn mono(seconds: u64) -> MonotonicInstant {
    MonotonicInstant::ZERO.after(Duration::from_secs(seconds))
}

fn at(seconds: u64) -> WarmInstant {
    WarmInstant::new(mono(seconds), (seconds * 1000).cast_signed())
}

fn input(id: u128) -> InputId {
    InputId::new(format!("warm-input-{id}")).expect("input ID")
}

const CADENCE: WarmCadence = WarmCadence {
    every: Duration::from_secs(240),
    keep_warm_for: Duration::from_secs(3600),
};

/// Oracle: design note §3.7 (M2).
#[test]
fn every_state_event_pair_reaches_exactly_the_declared_edges() {
    // Arrange
    let states = vec![
        CacheWarm::Cold {
            last_real_end: Some(at(0)),
        },
        CacheWarm::Busy {
            real: true,
            last_real_end: None,
            warm: None,
        },
        CacheWarm::Busy {
            real: false,
            last_real_end: Some(at(0)),
            warm: Some(input(1)),
        },
        CacheWarm::Armed {
            last_real_end: at(0),
            ended_at: at(0),
            fires_at: mono(240),
        },
        CacheWarm::Warming {
            input: input(1),
            last_real_end: at(0),
        },
    ];
    let events = vec![
        CacheWarmEvent::TurnStarted {
            input: Some(input(1)),
        },
        CacheWarmEvent::TurnEnded {
            at: at(10),
            now: at(10),
            cadence: CADENCE,
        },
        CacheWarmEvent::TurnEnded {
            at: at(10),
            now: at(310),
            cadence: CADENCE,
        },
        CacheWarmEvent::TurnEnded {
            at: at(9000),
            now: at(9000),
            cadence: CADENCE,
        },
        CacheWarmEvent::TimerFired {
            input: input(2),
            at: at(240),
            cadence: CADENCE,
        },
        CacheWarmEvent::TimerFired {
            input: input(5),
            at: at(301),
            cadence: CADENCE,
        },
        CacheWarmEvent::TimerFired {
            input: input(3),
            at: at(9000),
            cadence: CADENCE,
        },
        CacheWarmEvent::InputJoined { input: input(4) },
        CacheWarmEvent::WarmRefused,
        CacheWarmEvent::SessionGone,
    ];
    let cases = states.into_iter().flat_map(|state| {
        events
            .clone()
            .into_iter()
            .map(move |event| (state.clone(), event))
    });

    // Act
    let checked = check_state_machine_transitions::<CacheWarmMachine>(cases);

    // Assert
    assert_eq!(checked, Ok(()));
}

fn step(state: CacheWarm, event: CacheWarmEvent) -> (CacheWarm, Vec<CacheWarmEffect>) {
    CacheWarmMachine::transition(&state, event).unwrap_or((state, Vec::new()))
}

/// Oracle: today's provider_cache_warm.rs behaviour (R16). A real turn's end
/// arms one warm prompt; the warm turn's own end re-arms without extending
/// the window; a refusal waits for the next turn end.
#[test]
fn a_real_turn_arms_a_warm_prompt_and_its_own_turns_never_extend_the_window() {
    // Arrange
    let cold = CacheWarm::Cold {
        last_real_end: None,
    };

    // Act
    let (busy, _) = step(cold, CacheWarmEvent::TurnStarted { input: None });
    let (armed, arm) = step(
        busy,
        CacheWarmEvent::TurnEnded {
            at: at(100),
            now: at(100),
            cadence: CADENCE,
        },
    );
    let (warming, submit) = step(
        armed,
        CacheWarmEvent::TimerFired {
            input: input(7),
            at: at(340),
            cadence: CADENCE,
        },
    );
    let (warm_turn, _) = step(
        warming,
        CacheWarmEvent::TurnStarted {
            input: Some(input(7)),
        },
    );
    let (rearmed, _) = step(
        warm_turn,
        CacheWarmEvent::TurnEnded {
            at: at(400),
            now: at(400),
            cadence: CADENCE,
        },
    );
    let (refused_from, _) = step(
        rearmed.clone(),
        CacheWarmEvent::TimerFired {
            input: input(8),
            at: at(640),
            cadence: CADENCE,
        },
    );
    let (after_refusal, _) = step(refused_from, CacheWarmEvent::WarmRefused);

    // Assert
    assert_eq!(arm, vec![CacheWarmEffect::ArmTimer { at: mono(340) }]);
    assert_eq!(
        submit,
        vec![CacheWarmEffect::SubmitWarm { input: input(7) }]
    );
    assert_eq!(
        rearmed,
        CacheWarm::Armed {
            last_real_end: at(100),
            ended_at: at(400),
            fires_at: mono(640)
        }
    );
    assert_eq!(
        after_refusal,
        CacheWarm::Cold {
            last_real_end: Some(at(100))
        }
    );
}

/// Oracle: R16 over any order. A warm prompt is only submitted from Armed; an
/// arm is only made while the last real turn is inside the window; the
/// module's own warm turns never move the last real turn's end.
#[hegel::test]
fn any_event_order_keeps_the_warm_window(case: hegel::TestCase) {
    use hegel::generators as gs;
    let mut state = CacheWarm::Cold {
        last_real_end: None,
    };
    let mut mono_clock: u64 = 0;
    let mut utc_clock: i64 = 10_000_000;
    let mut minted: u128 = 0;
    for _ in 0..case.draw(gs::integers::<u8>().min_value(1).max_value(60)) {
        let delta = u64::from(case.draw(gs::integers::<u16>().max_value(2000)));
        mono_clock += delta;
        let utc_sleep = if case.draw(gs::integers::<u8>().max_value(7)) == 0 {
            i64::from(case.draw(gs::integers::<u16>().max_value(7200))) * 1000
        } else {
            0
        };
        utc_clock += (delta * 1000).cast_signed() + utc_sleep;
        let now = WarmInstant::new(mono(mono_clock), utc_clock);
        let event = match case.draw(gs::integers::<u8>().max_value(5)) {
            0 => {
                let own = match &state {
                    CacheWarm::Warming { input, .. } if case.draw(gs::booleans()) => {
                        Some(input.clone())
                    }
                    CacheWarm::Cold { .. }
                    | CacheWarm::Busy { .. }
                    | CacheWarm::Armed { .. }
                    | CacheWarm::Warming { .. } => None,
                };
                CacheWarmEvent::TurnStarted { input: own }
            }
            1 => {
                let age = if case.draw(gs::integers::<u8>().max_value(3)) == 0 {
                    Duration::from_secs(u64::from(case.draw(gs::integers::<u16>().max_value(600))))
                } else {
                    Duration::ZERO
                };
                CacheWarmEvent::TurnEnded {
                    at: now.before(age),
                    now,
                    cadence: CADENCE,
                }
            }
            2 => {
                minted += 1;
                CacheWarmEvent::TimerFired {
                    input: input(minted),
                    at: now,
                    cadence: CADENCE,
                }
            }
            3 => CacheWarmEvent::WarmRefused,
            4 => {
                minted += 1;
                CacheWarmEvent::InputJoined {
                    input: input(minted),
                }
            }
            _ => CacheWarmEvent::SessionGone,
        };
        let before = state.clone();
        let Ok((next, effects)) = CacheWarmMachine::transition(&state, event.clone()) else {
            continue;
        };
        for effect in &effects {
            match effect {
                CacheWarmEffect::SubmitWarm { .. } => {
                    let CacheWarm::Armed {
                        last_real_end,
                        ended_at,
                        ..
                    } = &before
                    else {
                        panic!("submitted from {before:?}");
                    };
                    assert!(
                        now.elapsed_since(*last_real_end) < CADENCE.keep_warm_for,
                        "submitted after the window"
                    );
                    assert!(
                        now.elapsed_since(*ended_at).saturating_sub(CADENCE.every)
                            <= missed_fire_grace(CADENCE.every),
                        "submitted past missed_fire_grace"
                    );
                }
                CacheWarmEffect::ArmTimer { .. } => {
                    let CacheWarm::Armed {
                        last_real_end,
                        ended_at,
                        ..
                    } = &next
                    else {
                        panic!("armed without the Armed state");
                    };
                    assert!(now.elapsed_since(*last_real_end) < CADENCE.keep_warm_for);
                    assert!(
                        now.elapsed_since(*ended_at)
                            <= CADENCE.every.saturating_add(SCHEDULE_MISSED_WARM_GRACE)
                    );
                }
                CacheWarmEffect::Disarm => {}
            }
        }
        if let (
            CacheWarm::Busy {
                real: false,
                last_real_end: was,
                ..
            },
            CacheWarmEvent::TurnEnded { .. },
        ) = (&before, &event)
        {
            assert_eq!(last_real(&next), *was, "an own warm turn moved the window");
        }
        state = next;
    }
}

/// Oracle: design note §3.7 ("Armed | TimerFired (window over) → Cold") and
/// today's begin_warm_turn: a timer that fires inside fire grace (15s late)
/// but after the last real turn's 1h window warms nothing and leaves the session cold.
#[test]
fn a_timer_firing_after_the_window_warms_nothing() {
    // Arrange: fires_at is 3590 (ended_at 3350 + 240); at 3605 it is 15s late
    // (inside 60s fire grace) but past keep_warm_for (3600s from last_real_end = 0).
    let armed = CacheWarm::Armed {
        last_real_end: at(0),
        ended_at: at(3350),
        fires_at: mono(3590),
    };

    // Act
    let (after, effects) = step(
        armed,
        CacheWarmEvent::TimerFired {
            input: input(1),
            at: at(3605),
            cadence: CADENCE,
        },
    );

    // Assert
    assert!(effects.is_empty(), "no warm prompt: {effects:?}");
    assert_eq!(
        after,
        CacheWarm::Cold {
            last_real_end: Some(at(0))
        }
    );
}

/// Oracle: today's mark_real_unless_warm (R16): an input that joins a warm
/// turn (a steer) makes it real work, so its end moves the window.
#[test]
fn an_input_joining_a_warm_turn_makes_it_real() {
    // Arrange
    let warming = CacheWarm::Warming {
        input: input(7),
        last_real_end: at(100),
    };
    let (warm_turn, _) = step(
        warming,
        CacheWarmEvent::TurnStarted {
            input: Some(input(7)),
        },
    );

    // Act
    let (joined, _) = step(warm_turn, CacheWarmEvent::InputJoined { input: input(8) });
    let (after, _) = step(
        joined,
        CacheWarmEvent::TurnEnded {
            at: at(400),
            now: at(400),
            cadence: CADENCE,
        },
    );

    // Assert
    assert_eq!(
        after,
        CacheWarm::Armed {
            last_real_end: at(400),
            ended_at: at(400),
            fires_at: mono(640)
        }
    );
}

#[test]
fn timer_fired_past_missed_fire_grace_and_utc_sleep_drop_to_cold_while_within_grace_submits() {
    let cadence = WarmCadence {
        every: Duration::from_secs(25 * 60),
        keep_warm_for: Duration::from_secs(3 * 3600),
    };
    let grace = missed_fire_grace(cadence.every).as_secs();
    assert_eq!(grace, 120);

    let armed = CacheWarm::Armed {
        last_real_end: at(0),
        ended_at: at(0),
        fires_at: mono(25 * 60),
    };

    // 1. Exactly at missed_fire_grace: still submits one warm prompt.
    let (warming, submit) = step(
        armed.clone(),
        CacheWarmEvent::TimerFired {
            input: input(10),
            at: at(25 * 60 + grace),
            cadence,
        },
    );
    assert_eq!(
        submit,
        vec![CacheWarmEffect::SubmitWarm { input: input(10) }]
    );
    assert_eq!(
        warming,
        CacheWarm::Warming {
            input: input(10),
            last_real_end: at(0),
        }
    );

    // 2. 1s past missed_fire_grace (inside keep_warm_for window): drops to Cold.
    let (cold, effects) = step(
        armed.clone(),
        CacheWarmEvent::TimerFired {
            input: input(11),
            at: at(25 * 60 + grace + 1),
            cadence,
        },
    );
    assert!(
        effects.is_empty(),
        "missed fire past grace sends nothing: {effects:?}"
    );
    assert_eq!(
        cold,
        CacheWarm::Cold {
            last_real_end: Some(at(0))
        }
    );

    // 3. Real macOS sleep: monotonic fires at exact 25m (0s mono lateness) while UTC jumped +2h.
    let after_mac_sleep = WarmInstant::new(mono(25 * 60), (25 * 60 + 2 * 3600) * 1000);
    let (cold_sleep, sleep_effects) = step(
        armed,
        CacheWarmEvent::TimerFired {
            input: input(12),
            at: after_mac_sleep,
            cadence,
        },
    );
    assert!(sleep_effects.is_empty());
    assert_eq!(
        cold_sleep,
        CacheWarm::Cold {
            last_real_end: Some(at(0))
        }
    );

    // 4. Restored TurnEnded past SCHEDULE_MISSED_WARM_GRACE drops inside CacheWarmMachine.
    let busy = CacheWarm::Busy {
        real: true,
        last_real_end: None,
        warm: None,
    };
    let (cold_restored, restored_effects) = step(
        busy.clone(),
        CacheWarmEvent::TurnEnded {
            at: at(0),
            now: at(25 * 60 + 31),
            cadence,
        },
    );
    assert!(restored_effects.is_empty());
    assert_eq!(
        cold_restored,
        CacheWarm::Cold {
            last_real_end: Some(at(0))
        }
    );

    // 5. Restored TurnEnded at exact 30s grace arms immediately at now.mono.
    let (armed_restored, armed_effects) = step(
        busy,
        CacheWarmEvent::TurnEnded {
            at: at(0),
            now: at(25 * 60 + 30),
            cadence,
        },
    );
    assert_eq!(
        armed_effects,
        vec![CacheWarmEffect::ArmTimer {
            at: mono(25 * 60 + 30)
        }]
    );
    assert_eq!(
        armed_restored,
        CacheWarm::Armed {
            last_real_end: at(0),
            ended_at: at(0),
            fires_at: mono(25 * 60 + 30),
        }
    );
}
