use super::*;
use crate::approval_notice_queue::{BusyNotices, DrainSettlement};

#[test]
fn repeat_is_reserved_before_submission_and_only_a_proven_nonwrite_restores_it() {
    let mut history = NoticeHistory::default();
    let now = Duration::ZERO;
    let key = ("parent", 42);
    assert_eq!(history.begin(key, now), NoticeStart::First);
    assert_eq!(history.begin(key, now), NoticeStart::Join);
    assert!(!history.settle(&key, NoticeResult::Unclear));
    assert_eq!(history.begin(key, now), NoticeStart::Repeat);
    assert_eq!(history.begin(key, now), NoticeStart::Join);
    assert!(!history.settle(&key, NoticeResult::DefiniteFailure));
    assert_eq!(history.begin(key, now), NoticeStart::Repeat);
    assert!(history.settle(&key, NoticeResult::Unclear));
    assert_eq!(history.begin(key, now), NoticeStart::AlreadyHandled);
    assert_eq!(history.begin(("other", 42), now), NoticeStart::First);
}

#[test]
fn old_taken_requests_do_not_evict_live_ones_or_block_other_sessions() {
    let mut history = NoticeHistory::default();
    for id in 0..2_000 {
        assert_eq!(history.begin(id, Duration::ZERO), NoticeStart::First);
        history.settle(&id, NoticeResult::Taken);
    }
    assert_eq!(
        history.begin(0, Duration::from_secs(3600)),
        NoticeStart::AlreadyHandled
    );
    assert_eq!(
        history.begin(0, Duration::from_secs(3901)),
        NoticeStart::First
    );
}

#[test]
fn only_ids_in_an_accepted_batch_are_taken() {
    for (result, expected) in [
        (DrainSettlement::Definite, NoticeStart::First),
        (DrainSettlement::Terminal, NoticeStart::First),
        (DrainSettlement::Uncertain, NoticeStart::Repeat),
        (DrainSettlement::Accepted, NoticeStart::AlreadyHandled),
    ] {
        let mut queue = BusyNotices::default();
        let mut history = NoticeHistory::default();
        for id in 0..65 {
            queue.retain(&1, 1, id);
        }
        let batch = queue.take(&1, 1).unwrap();
        assert!(batch.overflowed());
        assert_eq!(batch.ids().len(), 64);
        for id in batch.ids() {
            assert_eq!(history.begin(*id, Duration::ZERO), NoticeStart::First);
            history.settle(id, result.into());
        }
        queue.settle(&1, 1, batch, result);
        for id in 0..64 {
            assert_eq!(history.begin(id, Duration::ZERO), expected);
        }
        assert_eq!(history.begin(64, Duration::ZERO), NoticeStart::First);
    }
}

#[path = "generated_notice_history_test.rs"]
mod generated_notice_history_test;
