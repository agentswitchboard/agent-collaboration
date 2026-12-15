use super::*;
use central_engine_test_support::reach::ReachTracker;
use hegel::generators as gs;

#[test]
fn cursor_moves_only_over_the_returned_page() {
    let now = "2030-01-01T00:00:00Z".parse().unwrap();
    let mut reach = ReachTracker::new(&[
        "regression",
        "missing",
        "empty",
        "stalled",
        "overshoot",
        "partial",
        "last",
    ]);
    hegel::Hegel::new(|case: hegel::TestCase| {
        let position = |n: u64| ChangePosition::try_from(n).unwrap();
        let through = position(case.draw(gs::integers::<u64>().max_value(9_007_199_254_740_991)));
        let high = case.draw(gs::sampled_from(vec![
            through,
            ChangePosition::ZERO,
            position(9_007_199_254_740_991),
            position(case.draw(gs::integers::<u64>().max_value(9_007_199_254_740_991))),
        ]));
        let page = case.draw(gs::sampled_from(vec![
            None,
            Some(through),
            Some(high),
            Some(position(case.draw(
                gs::integers::<u64>().max_value(9_007_199_254_740_991),
            ))),
        ]));
        let result = plan_drain_cursor_advance(through, high, page, now);
        if high < through {
            assert_eq!(
                result,
                Err(corrupt("mail_workspace_drains.drained_through_position"))
            );
            reach.mark("regression");
        } else {
            match page {
                Some(last) if (through..high).contains(&last) && last != through => {
                    assert_eq!(result, Ok((last, Some(now))));
                    reach.mark("partial");
                }
                Some(last) if last == high && high > through => {
                    assert_eq!(result, Ok((high, None)));
                    reach.mark("last");
                }
                None if high == through => {
                    assert_eq!(result, Ok((through, None)));
                    reach.mark("empty");
                }
                invalid => {
                    assert_eq!(result, Err(corrupt("workspace_changes.position")));
                    reach.mark(match invalid {
                        None => "missing",
                        Some(last) if last > high => "overshoot",
                        Some(_) => "stalled",
                    });
                }
            }
        }
    })
    .settings(hegel::Settings::new().test_cases(2000).seed(Some(167)))
    .run();
    eprintln!("cursor reach {reach:?}");
    reach.assert_all_reached();
}
