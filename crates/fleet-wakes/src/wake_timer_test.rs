use super::*;
use central_engine_model::{IdSource, check_transitions};
use central_engine_test_support::timer::{ReplayIds, context, target, time};

struct InvalidIds;

impl IdSource for InvalidIds {
    fn next_id(&mut self) -> uuid::Uuid {
        uuid::Uuid::nil()
    }
}

#[test]
fn every_wake_state_event_and_id_version_has_an_exact_result() {
    assert_wake_results_at(4);
    assert_wake_results_at(10);
}

fn assert_wake_results_at(minute: i64) {
    let now = time(minute);
    let row = wake();
    let active = State::Active(row.clone());
    let due = Event::Due {
        occurrence: time(5),
    };
    let other_due = Event::Due {
        occurrence: time(10),
    };
    let stale = || Err(TransitionError::Stale);
    let finished = || Err(TransitionError::Domain(TimerRefusal::AlreadyFinished));
    let cancelled = || Ok((State::Disabled, vec![]));
    let queued = Ok((
        State::Done,
        vec![Effect::QueueMessage(mail::MessageRecord {
            message_id: "01890f2e-7b4c-7cc0-98c4-000000000010".parse().unwrap(),
            sender: mail::MessageSender::Central,
            target: row.target,
            body: mail::MessageBody::Wake {
                wake_id: row.id,
                text: row.text,
                delivery: None,
                generation_guard: None,
            },
            state: mail::MessageState::Queued,
            source: None,
            created_at: now,
            updated_at: now,
        })],
    ));
    let cases = [
        (
            active.clone(),
            due.clone(),
            queued,
            Err(TransitionError::Domain(TimerRefusal::InvalidIdentifier)),
        ),
        (active.clone(), other_due.clone(), stale(), stale()),
        (active, Event::Cancel, cancelled(), cancelled()),
        (State::Done, due.clone(), stale(), stale()),
        (State::Done, other_due.clone(), stale(), stale()),
        (State::Done, Event::Cancel, finished(), finished()),
        (State::Disabled, due, stale(), stale()),
        (State::Disabled, other_due, stale(), stale()),
        (State::Disabled, Event::Cancel, finished(), finished()),
    ];

    for (state, event, expected_v7, expected_invalid) in &cases {
        for _ in 0..2 {
            let actual =
                WakeTimer::transition(state, event.clone(), &mut context(minute, &mut ReplayIds));
            assert_eq!(
                &actual,
                expected_v7,
                "{state:?} + {} (v7)",
                event.event_tag()
            );
        }
        let actual = WakeTimer::transition(
            state,
            event.clone(),
            &mut Context {
                now,
                ids: &mut InvalidIds,
            },
        );
        assert_eq!(
            &actual,
            expected_invalid,
            "{state:?} + {} (invalid id)",
            event.event_tag()
        );
    }

    assert_eq!(
        check_transitions::<WakeTimer>(
            cases.into_iter().map(|(state, event, _, _)| (state, event)),
            &mut context(minute, &mut ReplayIds),
        ),
        Ok(())
    );
}

fn wake() -> WakeRow {
    WakeRow {
        id: "01890f2e-7b4c-7cc0-98c4-000000000002".parse().unwrap(),
        target: target(),
        due: time(5),
        text: "wake".to_owned().try_into().unwrap(),
        state: mail::WakeState::Active,
    }
}
