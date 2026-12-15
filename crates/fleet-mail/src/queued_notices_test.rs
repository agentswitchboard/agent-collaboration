#[test]
fn queued_notice_edit_is_checked_against_the_mail_schema() {
    macro_rules! checked_update {
        ($file:literal, $($argument:expr),+) => {
            sqlx::query_file!($file, $($argument),+)
        };
    }
    let _ = update_notice!(
        checked_update,
        "body",
        "state",
        "change",
        "workspace",
        None::<String>,
        "now",
        "id",
        "previous"
    );
}

#[test]
fn cancellation_scope_covers_every_pair_and_only_filters_fully_scoped_batches() {
    use super::*;
    use central_engine_test_support::reach::ReachTracker;
    use hegel::generators as gs;

    let mut reach = ReachTracker::new(&["empty", "wide", "mixed", "scoped", "duplicate"]);
    hegel::Hegel::new(|case: hegel::TestCase| {
        let id = |n: u8| format!("019f0000-0000-7000-8000-{n:012x}");
        let mut pairs = Vec::new();
        for _ in 0..case.draw(gs::integers::<usize>().max_value(32)) {
            let thread: ThreadId = id(case.draw(gs::integers::<u8>().max_value(6)))
                .parse()
                .unwrap();
            let recipient = case.draw(gs::integers::<u8>().max_value(8));
            let actor: Option<ActorIdentityId> =
                (recipient != 0).then(|| id(recipient + 10).parse().unwrap());
            pairs.push((thread, actor));
        }
        let input = pairs
            .iter()
            .map(|(t, a)| (t, a.as_ref()))
            .collect::<Vec<_>>();
        let mut expected_threads = pairs.iter().map(|(t, _)| t.to_string()).collect::<Vec<_>>();
        let mut expected_actors = pairs
            .iter()
            .filter_map(|(_, a)| a.as_ref().map(ToString::to_string))
            .collect::<Vec<_>>();
        let scoped = expected_actors.len() == pairs.len();
        expected_threads.sort();
        expected_threads.dedup();
        expected_actors.sort();
        expected_actors.dedup();
        match plan_cancellation_query_scope(&input) {
            CancellationQueryScope::Empty => {
                assert!(pairs.is_empty());
                reach.mark("empty");
            }
            CancellationQueryScope::ByThreads { thread_ids } => {
                assert!(!scoped);
                assert_eq!(thread_ids, expected_threads);
                reach.mark(if expected_actors.is_empty() {
                    "wide"
                } else {
                    "mixed"
                });
            }
            CancellationQueryScope::ByThreadsAndRecipients {
                thread_ids,
                recipients,
            } => {
                assert!(scoped && !pairs.is_empty());
                assert_eq!(thread_ids, expected_threads);
                assert_eq!(recipients, expected_actors);
                reach.mark("scoped");
            }
        }
        if expected_threads.len() < pairs.len() {
            reach.mark("duplicate");
        }
    })
    .settings(hegel::Settings::new().test_cases(2000).seed(Some(167)))
    .run();
    eprintln!("cancellation scope reach {reach:?}");
    reach.assert_all_reached();
}
