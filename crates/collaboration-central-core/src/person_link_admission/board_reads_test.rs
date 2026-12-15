use super::{StoredThread, decode_thread, integer};
use central_link_protocol::person_link_rpc::PersonBoardThreadState;
use central_storage::{CorruptReason, ReadOutcome, SqlValue, StoreFailure};

const THREAD: &str = "019ac1b0-0000-7000-8000-000000000001";
const POST_AT: &str = "2026-01-01T00:00:01.234Z";
const ACTIVITY_MS: i64 = 1_767_225_601_234;

fn decode_summary(
    count: i64,
    last_post_at: Option<&str>,
    preview: Option<&str>,
) -> Result<StoredThread, StoreFailure> {
    let optional_text =
        |value: Option<&str>| value.map_or(SqlValue::Null, |text| SqlValue::Text(text.to_owned()));
    let rows = ReadOutcome {
        columns: [
            "thread_id",
            "title",
            "state",
            "post_count",
            "last_post_at",
            "last_post_preview",
            "last_activity_at_ms",
            "seated",
        ]
        .map(str::to_owned)
        .to_vec(),
        rows: vec![vec![
            SqlValue::Text(THREAD.to_owned()),
            SqlValue::Text("Release".to_owned()),
            SqlValue::Text("open".to_owned()),
            integer(count)?,
            optional_text(last_post_at),
            optional_text(preview),
            integer(ACTIVITY_MS)?,
            SqlValue::Text("[]".to_owned()),
        ]],
    };
    decode_thread(&rows, &rows.rows[0])
}

#[track_caller]
fn assert_inconsistent_count(result: Result<StoredThread, StoreFailure>) {
    assert_eq!(
        result.err(),
        Some(StoreFailure::Corrupt {
            reason: CorruptReason::BadValue {
                column: "workspace_threads.post_count".to_owned(),
            },
        })
    );
}

#[test]
fn populated_thread_rejects_missing_post_time() {
    assert_inconsistent_count(decode_summary(1, None, Some("Ready")));
}

#[test]
fn populated_thread_rejects_missing_preview() {
    assert_inconsistent_count(decode_summary(1, Some(POST_AT), None));
}

#[test]
fn empty_thread_rejects_a_post_time() {
    assert_inconsistent_count(decode_summary(0, Some(POST_AT), None));
}

#[test]
fn empty_thread_rejects_a_preview() {
    assert_inconsistent_count(decode_summary(0, None, Some("Ready")));
}

#[test]
fn empty_thread_keeps_creation_activity_without_post_details() {
    let thread = decode_summary(0, None, None).unwrap();

    assert_eq!(thread.thread_id.as_str(), THREAD);
    assert_eq!(thread.title.as_str(), "Release");
    assert_eq!(thread.state, PersonBoardThreadState::Active);
    assert_eq!(thread.post_count, 0);
    assert_eq!(thread.last_activity_at_ms, ACTIVITY_MS);
    assert_eq!(thread.last_post_at_ms, None);
    assert_eq!(thread.last_post_preview, None);
    assert!(thread.seated.is_empty());
}

#[test]
fn populated_thread_keeps_both_post_details() {
    let thread = decode_summary(2, Some(POST_AT), Some("Ready")).unwrap();

    assert_eq!(thread.thread_id.as_str(), THREAD);
    assert_eq!(thread.title.as_str(), "Release");
    assert_eq!(thread.state, PersonBoardThreadState::Active);
    assert_eq!(thread.post_count, 2);
    assert_eq!(thread.last_activity_at_ms, ACTIVITY_MS);
    assert_eq!(thread.last_post_at_ms, Some(1_767_225_601_234));
    assert_eq!(thread.last_post_preview.as_deref(), Some("Ready"));
    assert!(thread.seated.is_empty());
}
