use super::*;
use AccountHarnessKind::{Claude, Codex};
use hegel::generators as gs;
use reach_test_support::ReachTracker;

fn account(index: u8) -> AccountProfileId {
    AccountProfileId::new_v7(u64::from(index), [index; 10])
}

/// Any order of turns that end, limits that are reported and reads: no reason is lost, one
/// read of an account runs at a time, and only a limit is read before the pause is over.
#[test]
fn every_reason_is_followed_by_a_read_that_keeps_its_pause() {
    let mut reach = ReachTracker::new(&[
        "kept during a read",
        "kept during the pause",
        "limit in the pause",
        "refused a second read",
        "two accounts",
    ]);
    hegel::Hegel::new(|case| {
        let mut reads = UsageReads::default();
        let mut now = ClockInstant::ZERO;
        // What a reader expects of each account: running, the last end, and what is wanted.
        let mut expected = [(false, None::<ClockInstant>, None::<UsageReadReason>); 2];
        let harness = [Codex, Claude];
        for _ in 0..case.draw(gs::integers::<u8>().min_value(4).max_value(40)) {
            let index = case.draw(gs::integers::<u8>().max_value(1));
            let id = account(index);
            let entry = &mut expected[usize::from(index)];
            match case.draw(gs::integers::<u8>().max_value(4)) {
                0 | 1 => {
                    let limit = case.draw(gs::booleans());
                    let reason = if limit {
                        UsageReadReason::Refusal
                    } else {
                        UsageReadReason::Work
                    };
                    reads.want(id, harness[usize::from(index)], reason);
                    if entry.0 {
                        reach.mark("kept during a read");
                    }
                    entry.2 = entry.2.max(Some(reason));
                }
                2 => {
                    let began = reads.begin(id);
                    assert_eq!(began, !entry.0);
                    if began {
                        *entry = (true, entry.1, None);
                    } else {
                        reach.mark("refused a second read");
                    }
                }
                3 if entry.0 => {
                    reads.ended(id, now);
                    *entry = (false, Some(now), entry.2);
                }
                _ => now += Duration::from_secs(case.draw(gs::integers::<u64>().max_value(200))),
            }
            let due_at = |index: usize| {
                let (running, ended, wanted) = expected[index];
                let pause = [60, 300][index];
                match (running, wanted?, ended) {
                    (true, _, _) => None,
                    (false, UsageReadReason::Refusal, _) | (false, _, None) => {
                        Some(ClockInstant::ZERO)
                    }
                    (false, UsageReadReason::Work, Some(ended)) => {
                        Some(ended.after(Duration::from_secs(pause)))
                    }
                }
            };
            let waiting = [due_at(0), due_at(1)];
            let due: Vec<_> = (0u8..2)
                .filter(|i| waiting[usize::from(*i)].is_some_and(|at| at <= now))
                .map(account)
                .collect();
            if due.is_empty() {
                assert_eq!(reads.due(now), Err(waiting.into_iter().flatten().min()));
                if waiting.iter().any(Option::is_some) {
                    reach.mark("kept during the pause");
                }
            } else {
                assert_eq!(reads.due(now), Ok(due.clone()));
                if due.len() == 2 {
                    reach.mark("two accounts");
                }
                if (0..2).any(|i| {
                    expected[i].2 == Some(UsageReadReason::Refusal)
                        && reads.is_paused(account([0, 1][i]), harness[i], now)
                }) {
                    reach.mark("limit in the pause");
                }
            }
        }
    })
    .settings(hegel::Settings::new().test_cases(300))
    .run();
    eprintln!("usage reads: {reach:?}");
    reach.assert_all_reached();
}

#[test]
fn codex_end_is_coalesced_until_sixty_seconds_but_a_limit_reads_now() {
    let mut reads = UsageReads::default();
    let id = account(1);
    let now = ClockInstant::ZERO;
    assert!(reads.begin(id));
    reads.ended(id, now);
    for _ in 0..2 {
        reads.want(id, Codex, UsageReadReason::Work);
    }
    let due = now.after(Duration::from_secs(60));
    assert_eq!(
        reads.due(now.after(Duration::from_secs(59))),
        Err(Some(due))
    );
    assert_eq!(reads.due(due), Ok(vec![id]));
    assert!(reads.begin(id));
    reads.ended(id, due);
    reads.want(id, Codex, UsageReadReason::Refusal);
    assert_eq!(reads.due(due), Ok(vec![id]));
}
