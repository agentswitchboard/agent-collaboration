use super::*;
use hegel::generators as gs;
use std::time::Duration;

fn at(ms: u64) -> ClockInstant {
    ClockInstant::ZERO.after(Duration::from_millis(ms))
}

#[test]
fn a_stop_mark_counts_older_entries_even_when_newer_work_has_an_earlier_timestamp() {
    let mut book = SaveBook::default();
    let prior = book.take(at(1));
    assert!(book.refused(prior, SaveRefusal::Unplaceable));
    let waiting = book.take(at(10));
    let attempt = book.writing(waiting).unwrap();
    assert!(book.retry(waiting, attempt, RecordingBehindReason::Busy));
    let confirmed = book.take(at(10));
    let attempt = book.writing(confirmed).unwrap();
    assert!(book.saved(confirmed, attempt));
    let mark = book.mark();

    let newer = book.take(at(5));
    let attempt = book.writing(newer).unwrap();
    assert!(book.retry(newer, attempt, RecordingBehindReason::Full));
    let tied = book.take(at(10));
    assert!(book.refused(tied, SaveRefusal::Unplaceable));
    assert_eq!(
        book.status_before(&mark, at(100)),
        SaveStatus {
            unsaved: 1,
            oldest_unsaved_ms: 90,
            trouble: Some(RecordingBehindReason::Busy),
            lost: 1,
        }
    );
    assert!(book.give_up(waiting, GiveUpReason::WriterEnded));
    assert!(!book.settled_before(&mark));
    assert!(book.not_shown(confirmed));
    assert!(book.settled_before(&mark));
    assert_eq!(
        book.status_before(&mark, at(100)),
        SaveStatus {
            lost: 2,
            ..Default::default()
        }
    );
    assert_eq!(
        book.status(at(100)),
        SaveStatus {
            unsaved: 1,
            oldest_unsaved_ms: 95,
            trouble: Some(RecordingBehindReason::Full),
            lost: 3,
        }
    );
}

#[test]
fn staging_a_draft_keeps_its_intake_time_only_if_it_needs_a_record() {
    let mut book = SaveBook::default();
    let live = book.reserve_candidate(at(1));
    let lasting = book.reserve_candidate(at(5));
    assert_eq!(book.status(at(10_001)).oldest_unsaved_ms, 10_000);
    assert!(book.writing(live).is_none());
    assert!(!book.resolve_candidate(live, false));
    assert!(!book.resolve_candidate(live, true));
    assert!(book.resolve_candidate(lasting, true));
    assert!(!book.resolve_candidate(lasting, false));
    assert_eq!(
        book.status(at(10_001)),
        SaveStatus {
            unsaved: 1,
            lost: 0,
            oldest_unsaved_ms: 9_996,
            trouble: None,
        }
    );
    let write = book.writing(lasting).unwrap();
    assert!(book.saved(lasting, write));
    assert!(book.not_shown(lasting));
    assert!(book.is_empty());
    assert_eq!(book.status(at(300_000)), SaveStatus::default());
}

#[test]
fn a_retry_keeps_its_first_age_and_a_newer_confirmation_cannot_hide_it() {
    let mut book = SaveBook::default();
    let first = book.take(at(0));
    let second = book.take(at(1));
    let attempt = book.writing(first).unwrap();
    assert!(book.retry(first, attempt, RecordingBehindReason::Busy));
    let retry = book.writing(first).unwrap();
    assert_ne!(attempt, retry);
    assert!(!book.saved(first, attempt));
    assert!(!book.retry(first, attempt, RecordingBehindReason::Damaged));
    assert!(!book.refused_attempt(first, attempt, SaveRefusal::Unplaceable));
    let newer = book.writing(second).unwrap();
    assert!(book.saved(second, newer));
    assert!(book.not_shown(second));
    for age in [9_999, 10_000, 10_001, 300_000] {
        assert_eq!(
            book.status(at(age)),
            SaveStatus {
                unsaved: 1,
                lost: 0,
                oldest_unsaved_ms: age,
                trouble: None,
            }
        );
    }
    assert!(book.saved(first, retry));
    assert_eq!(book.status(at(300_000)), SaveStatus::default());
    assert!(!book.is_empty());
    assert!(!book.give_up(first, GiveUpReason::SecondStop));
    assert!(book.shown(first));
    assert!(book.is_empty());
}

#[test]
fn duplicate_endings_and_another_episode_preserve_the_exact_loss_count() {
    let mut book = SaveBook::default();
    let left = book.take(at(0));
    let right = book.take(at(0));
    assert_ne!(left, right);
    assert!(book.refused(left, SaveRefusal::Unplaceable));
    assert!(!book.give_up(left, GiveUpReason::WriterEnded));
    assert_eq!(
        book.status(at(1)),
        SaveStatus {
            unsaved: 1,
            lost: 1,
            oldest_unsaved_ms: 1,
            trouble: None,
        }
    );
    assert!(book.give_up(right, GiveUpReason::WriterEnded));
    assert!(!book.refused(right, SaveRefusal::Unplaceable));
    let third = book.take(at(0));
    assert!(!book.give_up(left, GiveUpReason::SecondStop));
    assert_eq!(
        book.status(at(2)),
        SaveStatus {
            unsaved: 1,
            lost: 2,
            oldest_unsaved_ms: 2,
            trouble: None,
        }
    );
    let attempt = book.writing(third).unwrap();
    assert!(book.saved(third, attempt));
    assert!(book.shown(third));
    assert_eq!(
        book.status(at(300_000)),
        SaveStatus {
            unsaved: 0,
            lost: 2,
            oldest_unsaved_ms: 0,
            trouble: None,
        }
    );
    assert!(book.is_empty());
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Expected {
    Candidate,
    Queued(Option<RecordingBehindReason>),
    Sent(SaveAttempt),
    OnDisk,
    Done,
    Lost,
}

#[derive(Debug)]
struct Record {
    key: SaveKey,
    ms: u64,
    state: Expected,
}

fn check(book: &SaveBook, all: &[Record], now: u64) {
    let mut n = 0;
    let mut oldest = None;
    let mut lost = 0;
    let mut on_disk = 0;
    for record in all {
        match record.state {
            Expected::Candidate | Expected::Queued(_) | Expected::Sent(_) => {
                n += 1;
                oldest = Some(oldest.map_or(record.ms, |ms: u64| ms.min(record.ms)));
            }
            Expected::OnDisk => on_disk += 1,
            Expected::Lost => lost += 1,
            Expected::Done => {}
        }
    }
    let status = book.status(at(now));
    assert_eq!(status.unsaved != 0, n > 0);
    assert_eq!(status.unsaved, n);
    assert_eq!(status.lost, lost);
    let oldest_retry = all
        .iter()
        .filter_map(|record| {
            if let Expected::Queued(Some(reason)) = record.state {
                Some((record.ms, reason))
            } else {
                None
            }
        })
        .min_by_key(|(ms, _)| *ms);
    assert_eq!(status.trouble, oldest_retry.map(|(_, reason)| reason));
    assert_eq!(status.oldest_unsaved_ms, oldest.map_or(0, |ms| now - ms));
    assert_eq!(book.oldest(), oldest.map(at));
    assert_eq!(book.is_empty(), n + on_disk == 0);
}

#[test]
fn generated_overlapping_tasks_share_one_exact_session_history() {
    let mut coverage = [0_usize; 7];
    hegel::Hegel::new(|case| {
        let mut book = SaveBook::default();
        let mut records = Vec::new();
        let mut now = 0;
        check(&book, &records, now);
        for _ in 0..case.draw(gs::integers::<u8>().max_value(80)) {
            now += match case.draw(gs::integers::<u8>().max_value(6)) {
                0 => 9_999,
                1 => 10_000,
                2 => 10_001,
                3 => 300_000,
                4 => case.draw(gs::integers::<u64>().max_value(1_000_000)),
                _ => 0,
            };
            if records.is_empty() || case.draw(gs::integers::<u8>().max_value(4)) == 0 {
                // A fresh publisher may receive a delayed batch with an earlier timestamp.
                let ms = if case.draw(gs::booleans()) {
                    now
                } else {
                    case.draw(gs::integers::<u64>().max_value(now))
                };
                let (key, state) = if case.draw(gs::booleans()) {
                    (book.take(at(ms)), Expected::Queued(None))
                } else {
                    (book.reserve_candidate(at(ms)), Expected::Candidate)
                };
                assert!(records.iter().all(|record| record.key != key));
                records.push(Record { key, ms, state });
                if book.status(at(now)).unsaved > 1 {
                    coverage[0] += 1;
                }
            } else {
                let ix = case.draw(gs::integers::<usize>().max_value(records.len() - 1));
                let record = records.get_mut(ix).unwrap();
                let key = record.key;
                let action = case.draw(gs::integers::<u8>().max_value(7));
                record.state = match record.state {
                    Expected::Candidate => {
                        let lasting = case.draw(gs::booleans());
                        assert_eq!(book.resolve_candidate(key, lasting), lasting);
                        if lasting {
                            Expected::Queued(None)
                        } else {
                            coverage[1] += 1;
                            Expected::Done
                        }
                    }
                    Expected::Queued(_) | Expected::Sent(_) if action == 0 => {
                        assert!(book.give_up(key, GiveUpReason::SecondStop));
                        coverage[2] += 1;
                        Expected::Lost
                    }
                    Expected::Queued(_) | Expected::Sent(_) if action == 1 => {
                        assert!(book.refused(
                            key,
                            SaveRefusal::Log(crate::SessionLogEventRefusal::ItemNotOpen)
                        ));
                        coverage[3] += 1;
                        Expected::Lost
                    }
                    Expected::Queued(_) => Expected::Sent(book.writing(key).unwrap()),
                    Expected::Sent(attempt) if action < 4 => {
                        let reason = if action == 2 {
                            RecordingBehindReason::Full
                        } else {
                            RecordingBehindReason::Busy
                        };
                        assert!(book.retry(key, attempt, reason));
                        assert!(!book.saved(key, attempt));
                        coverage[4] += 1;
                        Expected::Queued(Some(reason))
                    }
                    Expected::Sent(attempt) => {
                        assert!(book.saved(key, attempt));
                        assert!(!book.saved(key, attempt));
                        coverage[5] += 1;
                        Expected::OnDisk
                    }
                    Expected::OnDisk => {
                        assert!(!book.give_up(key, GiveUpReason::SecondStop));
                        if case.draw(gs::booleans()) {
                            assert!(book.shown(key));
                        } else {
                            assert!(book.not_shown(key));
                        }
                        coverage[6] += 1;
                        Expected::Done
                    }
                    Expected::Lost | Expected::Done => {
                        assert!(!book.refused(key, SaveRefusal::Unplaceable));
                        assert!(book.writing(key).is_none());
                        record.state
                    }
                };
            }
            check(&book, &records, now);
        }
    })
    .settings(hegel::Settings::new().test_cases(2_000))
    .run();
    eprintln!(
        "overlap, live-only, second stop, refusal, retry, saved, readers settled: {coverage:?}"
    );
    assert!(coverage.into_iter().all(|count| count > 0));
}
