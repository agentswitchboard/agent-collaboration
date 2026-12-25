use super::{Change, State, transition};

#[test]
fn completed_survives_every_following_report_cancel_deadline_and_restart() {
    use hegel::generators as gs;
    hegel::Hegel::new(|case| {
        let mut state = State::EnvelopeRelayed;
        let complete_at = case.draw(gs::integers::<u8>().max_value(15));
        for n in 0..32 {
            let action = if n == complete_at {
                Change::Complete
            } else {
                match case.draw(gs::integers::<u8>().max_value(5)) {
                    0 => Change::Complete,
                    1 => Change::Fail("begin_refused".into()),
                    2 => Change::Cancel,
                    3 => Change::Expire,
                    4 => Change::Offline,
                    _ => Change::Unknown,
                }
            };
            let previous = state;
            state = transition(state, &action, None).unwrap_or(state);
            if previous == State::Completed || n >= complete_at {
                assert_eq!(state, State::Completed);
            }
        }
    })
    .run();
}
