use super::ReachTracker;

#[test]
fn each_required_label_can_be_reached_more_than_once() {
    let mut reach = ReachTracker::new(&["dispatch", "finish"]);
    reach.mark("dispatch");
    reach.mark("dispatch");
    reach.mark("finish");

    reach.assert_all_reached();
}

#[test]
#[should_panic(expected = "unknown reach label: dispatched")]
fn marking_an_unregistered_label_fails_at_the_call() {
    ReachTracker::new(&["dispatch"]).mark("dispatched");
}

#[test]
#[should_panic(
    expected = "unreached labels (1/2): [\"finish\"]; reach counts: {\"dispatch\": 2, \"finish\": 0}"
)]
fn missing_labels_report_their_names_and_the_observed_counts() {
    let mut reach = ReachTracker::new(&["finish", "dispatch"]);
    reach.mark("dispatch");
    reach.mark("dispatch");

    reach.assert_all_reached();
}
