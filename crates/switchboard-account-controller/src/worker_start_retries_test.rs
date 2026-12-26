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
            "a program",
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

#[derive(Clone, Default)]
struct Log(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);
impl std::io::Write for Log {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let mut log = self
            .0
            .lock()
            .map_err(|_| std::io::Error::other("poisoned"))?;
        log.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// A caller hears only the last reason. The log has the reason of every attempt.
#[test]
fn every_attempt_that_brought_no_worker_is_logged_with_its_reason() {
    let log = Log::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();
    let attempts = RefCell::new(0);
    let answer: Result<(), _> = tracing::subscriber::with_default(subscriber, || {
        futures_util::FutureExt::now_or_never(start_with_retries(
            "Claude for account 7",
            || {
                ready(Err(match attempts.replace_with(|count| *count + 1) {
                    0 => StartAttemptError::Failed("first reason".to_owned()),
                    1 => StartAttemptError::Failed("second reason".to_owned()),
                    _ => StartAttemptError::Refused("sign in again"),
                }))
            },
            |_| ready(Ok(())),
        ))
        .unwrap()
    });
    assert!(matches!(answer, Err(StartAttemptError::Refused(_))));
    let log = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    let lines: Vec<_> = log.lines().collect();
    assert_eq!(lines.len(), 3, "{log}");
    for (line, reason) in lines
        .iter()
        .zip(["first reason", "second reason", "sign in again"])
    {
        assert!(line.contains(reason), "{line}");
        assert!(line.contains("Claude for account 7"), "{line}");
    }
}
