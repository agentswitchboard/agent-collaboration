//! V34: one continuous reply saved at every 100 ms interval and stopped outright mid-stream.
//! Each interval save is witnessed with the time its text was taken; the restart repair marks
//! the reply interrupted with exactly the last saved text; a save for the reply after that is
//! refused; and no draft save ever used an event number. The build that saves only at the
//! end and the build that appends the whole text each time both fail the record (R46).

use switchboard_session_log::{
    DraftLayout, DraftPart, DraftRefusal, DraftRowInput, ItemState, SessionLogGroupMember,
    SessionLogKey, SessionLogMemberOutcome, SessionLogStore,
};

use crate::crash_child::{SESSION, Snapshot, read_snapshot, run_child};

/// The child's base time; interval `n` is taken `n × 100 ms` after it.
const AT_MS: i64 = 1_765_000_000_000;
const INTERVALS: usize = 8;
/// Session, open item, eight interval saves, then the finish.
const FINISH_STEP: usize = INTERVALS + 3;

/// The independent record of the stream: its text after `intervals` interval saves.
fn streamed_text(intervals: usize) -> String {
    (1..=intervals)
        .map(|word| format!("w{word}"))
        .collect::<Vec<_>>()
        .join(" ")
}

fn intervals_saved_before(step: usize) -> usize {
    step.saturating_sub(3).min(INTERVALS)
}

fn interrupted_record(intervals: usize) -> Snapshot {
    Snapshot::default()
        .kinds(&[
            "turnStarted",
            "itemOpened",
            "itemInterrupted",
            "turnInterrupted",
        ])
        .view(&[(
            "item-a",
            ItemState::Interrupted,
            streamed_text(intervals).as_str(),
        )])
}

async fn newest_number(store: &mut SessionLogStore) -> u64 {
    store
        .head(&SessionLogKey::new(SESSION))
        .await
        .expect("head")
        .expect("session log")
        .newest_event_number
}

async fn reopen(log: &std::path::Path) -> SessionLogStore {
    SessionLogStore::open(log).await.expect("reopen log")
}

#[tokio::test]
async fn a_stream_cut_mid_way_recovers_exactly_its_last_interval_save_and_numbers_nothing() {
    for step in 3..=FINISH_STEP {
        let folder = tempfile::tempdir().expect("temp folder");
        let log = folder
            .path()
            .join(switchboard_session_log::SESSION_LOG_FILE_NAME);

        let run = run_child(&log, "v34", Some((step, "BeforeCommit")), &[]);
        let mut store = reopen(&log).await;
        let saved = intervals_saved_before(step);
        let drafts = store
            .draft_texts(&SessionLogKey::new(SESSION), "item-a")
            .await
            .expect("drafts");
        let numbered_before_repair = newest_number(&mut store).await;
        store.repair_open_work(AT_MS).await.expect("repair");
        let repaired = read_snapshot(&mut store).await;
        let history_id = store
            .head(&SessionLogKey::new(SESSION))
            .await
            .expect("head")
            .expect("session log")
            .history_id;
        let late_save = store
            .commit_group(
                &[SessionLogGroupMember::Draft(DraftRowInput {
                    session_key: SessionLogKey::new(SESSION),
                    history_id,
                    item_id: "item-a".parse().expect("item id"),
                    part: DraftPart::Text,
                    attempt: 1,
                    revision: u64::try_from(saved).expect("revision") + 1,
                    extends_revision: u64::try_from(saved).expect("revision"),
                    layout: DraftLayout::Replace,
                    text: "sent after the restart".to_owned(),
                    captured_at_ms: AT_MS,
                })],
                AT_MS,
            )
            .await
            .expect("late save answered");
        let numbered_after = newest_number(&mut store).await;

        assert!(run.aborted, "step {step} was cut");
        assert_eq!(run.confirmed, step - 1);
        let witnessed = drafts
            .iter()
            .map(|draft| (draft.text.clone(), draft.captured_at_ms))
            .collect::<Vec<_>>();
        let expected = (saved > 0)
            .then(|| {
                (
                    streamed_text(saved),
                    AT_MS + i64::try_from(saved * 100).expect("interval"),
                )
            })
            .into_iter()
            .collect::<Vec<_>>();
        assert_eq!(
            witnessed, expected,
            "the last interval save and when its text was taken, cut at step {step}"
        );
        assert_eq!(
            numbered_before_repair, 2,
            "interval saves use no event number"
        );
        assert_eq!(repaired, interrupted_record(saved), "cut at step {step}");
        assert_eq!(
            late_save,
            [SessionLogMemberOutcome::DraftRefused(
                DraftRefusal::ItemNotOpen
            )],
            "a save for the interrupted reply is refused"
        );
        assert_eq!(numbered_after, 4, "the refused save numbered nothing");
    }
}

#[tokio::test]
async fn the_end_only_and_naive_append_builds_fail_the_record() {
    let cut_step = 8;
    let saved = intervals_saved_before(cut_step);
    let mut recovered = Vec::new();
    for build in ["v34-end-only", "v34-naive-append"] {
        let folder = tempfile::tempdir().expect("temp folder");
        let log = folder
            .path()
            .join(switchboard_session_log::SESSION_LOG_FILE_NAME);
        let run = run_child(&log, build, Some((cut_step, "BeforeCommit")), &[]);
        let mut store = reopen(&log).await;
        store.repair_open_work(AT_MS).await.expect("repair");
        let seen = read_snapshot(&mut store).await;
        assert_eq!(run.confirmed, cut_step - 1);
        assert_ne!(
            seen,
            interrupted_record(saved),
            "{build}: the record rejects this build"
        );
        recovered.push(seen.view.first().map(|(_, _, text)| text.clone()));
    }

    assert_eq!(
        recovered,
        [
            Some(String::new()),
            Some("w1w1 w2w1 w2 w3w1 w2 w3 w4w1 w2 w3 w4 w5".to_owned())
        ]
    );
}
