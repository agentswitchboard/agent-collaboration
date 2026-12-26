use super::*;
use hegel::generators as gs;
use reach_test_support::ReachTracker;
use std::{cell::RefCell, future::ready};

/// Whatever the attempts answer, the pauses between them are 1, 2, 4 and 8 seconds, and
/// the caller gets the first success, the first refusal or the fifth reason in a row.
#[test]
fn a_start_is_attempted_five_times_with_growing_pauses() {
    let mut reach = ReachTracker::new(&["started", "refused", "gave up", "stopped in a pause"]);
    hegel::Hegel::new(|case| {
        let fails = case.draw(gs::integers::<u32>().max_value(7));
        let then_refused = case.draw(gs::booleans());
        let stop_at_pause = case.draw(gs::integers::<usize>().max_value(8));
        let attempts = RefCell::new(0);
        let pauses = RefCell::new(Vec::new());
        let answer = futures_util::FutureExt::now_or_never(start_with_retries(
            || {
                let attempt = attempts.replace_with(|count| *count + 1);
                ready(if attempt < fails {
                    Err(StartAttemptError::Failed(format!("reason {attempt}")))
                } else if then_refused {
                    Err(StartAttemptError::Refused("refused"))
                } else {
                    Ok(attempt)
                })
            },
            |delay| {
                pauses.borrow_mut().push(delay.as_secs());
                ready(if pauses.borrow().len() == stop_at_pause {
                    Err("stopped")
                } else {
                    Ok(())
                })
            },
        ))
        .unwrap();
        let pauses = pauses.into_inner();
        assert_eq!(pauses[..], [1, 2, 4, 8][..pauses.len()]);
        let wanted = usize::try_from(fails.min(4)).unwrap();
        if stop_at_pause > 0 && stop_at_pause <= wanted {
            reach.mark("stopped in a pause");
            assert!(matches!(answer, Err(StartAttemptError::Refused("stopped"))));
            assert_eq!(pauses.len(), stop_at_pause);
            return;
        }
        assert_eq!(pauses.len(), wanted);
        assert_eq!(attempts.into_inner(), fails.min(4) + 1);
        match answer {
            Ok(attempt) => {
                reach.mark("started");
                assert_eq!(attempt, fails);
            }
            Err(StartAttemptError::Refused(reason)) => {
                reach.mark("refused");
                assert_eq!(reason, "refused");
            }
            Err(StartAttemptError::Failed(reason)) => {
                reach.mark("gave up");
                assert!(fails >= 5);
                assert_eq!(reason, "reason 4");
            }
        }
    })
    .settings(hegel::Settings::new().seed(Some(0xd205)))
    .run();
    eprintln!("{reach:?}");
    reach.assert_all_reached();
}
