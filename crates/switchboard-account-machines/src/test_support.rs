use reach_test_support::ReachTracker;
use state_machine_core::{StateMachine, check_state_machine_transitions};

pub(crate) fn check_table<M: StateMachine>(states: &[M::State], events: &[M::Event]) {
    check_state_machine_transitions::<M>(states.iter().flat_map(|state| {
        events
            .iter()
            .map(move |event| (state.clone(), event.clone()))
    }))
    .unwrap();
}

pub(crate) fn campaign(
    labels: &[&'static str],
    mut history: impl FnMut(&hegel::TestCase, &mut ReachTracker),
) {
    let mut reach = ReachTracker::new(labels);
    hegel::Hegel::new(|case| history(&case, &mut reach))
        .settings(hegel::Settings::new().test_cases(300))
        .run();
    eprintln!("account histories: {reach:?}");
    reach.assert_all_reached();
}
