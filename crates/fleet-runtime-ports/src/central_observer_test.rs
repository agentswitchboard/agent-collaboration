use super::SkippedStoredRows;
use crate::workspace_decode_error::corrupt;
use central_storage::{CorruptReason, StoreFailure};

#[test]
fn missing_column_fails_the_read_without_counting_another_damaged_row() {
    let mut skipped = SkippedStoredRows::default();
    assert_eq!(
        skipped.readable::<()>("damaged", Err(corrupt("registered_at"))),
        Ok(None)
    );
    let unknown = StoreFailure::Corrupt {
        reason: CorruptReason::UnknownKind {
            column: "agent_program".to_owned(),
        },
    };
    assert_eq!(skipped.readable::<()>("unknown", Err(unknown)), Ok(None));
    let missing = StoreFailure::Corrupt {
        reason: CorruptReason::MissingColumn {
            column: "registered_at".to_owned(),
        },
    };
    assert_eq!(
        skipped.readable::<()>("other", Err(missing.clone())),
        Err(missing)
    );
    assert_eq!(skipped.count(), 2);
    assert_eq!(skipped.ids(), ["damaged", "unknown"]);
}

#[test]
fn skipped_rows_store_only_safe_ids_and_count_beyond_the_sample() {
    let mut skipped = SkippedStoredRows::default();
    let boundary = "a".repeat(128);
    let too_long = "a".repeat(129);
    for (raw, expected) in [
        ("", "-"),
        ("aZ0._-9", "aZ0._-9"),
        (boundary.as_str(), boundary.as_str()),
        (too_long.as_str(), "unprintable"),
        ("a b", "unprintable"),
        ("a\nb", "unprintable"),
        ("a/b", "unprintable"),
        ("é", "unprintable"),
    ] {
        assert_eq!(
            skipped.readable::<()>(raw, Err(corrupt("fixture"))),
            Ok(None)
        );
        assert_eq!(skipped.ids().last().map(String::as_str), Some(expected));
    }
    for _ in 0..13 {
        assert_eq!(
            skipped.readable::<()>("another", Err(corrupt("fixture"))),
            Ok(None)
        );
    }
    assert_eq!(skipped.count(), 21);
    assert_eq!(skipped.ids().len(), 20);
    assert_eq!(skipped.readable("valid", Ok(1)), Ok(Some(1)));
    assert_eq!(
        skipped.readable::<()>("down", Err(StoreFailure::Unavailable)),
        Err(StoreFailure::Unavailable)
    );
    assert_eq!(skipped.count(), 21);
}
