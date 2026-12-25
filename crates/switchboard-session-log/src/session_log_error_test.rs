use super::{SessionLogStoreError, UnknownStoredKind};
use crate::SessionLogDecodeError;

#[test]
fn safe_log_detail_names_fields_without_forwarding_stored_or_driver_text() {
    let source = || sqlx::Error::Protocol("private prompt".into());
    let cases = [
        (
            SessionLogStoreError::InvalidRow("entry_version"),
            "entry_version",
        ),
        (
            SessionLogStoreError::UnknownKind(UnknownStoredKind {
                column: "item_state",
            }),
            "item_state",
        ),
        (
            SessionLogStoreError::Decode(SessionLogDecodeError::UnknownEncoding(
                "private event".into(),
            )),
            "decode",
        ),
        (
            SessionLogStoreError::Migration(sqlx::migrate::MigrateError::Execute(source())),
            "migration",
        ),
        (SessionLogStoreError::from_sqlx(source()), "store"),
    ];
    for (error, expected) in cases {
        assert_eq!(error.safe_log_detail(), expected);
    }
}
