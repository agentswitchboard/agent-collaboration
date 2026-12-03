//! Read one item's current occurrence from the Engine due table on a lent transaction, so a
//! failure observed for one occurrence is charged only while the table still stands for it.
use crate::DueItemKey;
use central_storage::StoreFailure;
use fleet_lent_transaction::CentralTransaction;
use sqlx::{ColumnIndex, Database, Decode, Encode, IntoArguments, Type};

#[derive(sqlx::FromRow)]
struct StoredDueOccurrence {
    #[sqlx(rename = "occurrence_ms?: i64")]
    occurrence_ms: Option<i64>,
}

macro_rules! due_item_occurrence_query {
    ($emit:ident, $kind:expr, $subject:expr) => {
        $emit!("src/queries/read_due_item_occurrence.sql", $kind, $subject)
    };
}

/// The occurrence the item's due entry stands for now, or `None` when it has no entry or its
/// stored occurrence is not a readable integer.
pub async fn due_item_occurrence<T: CentralTransaction>(
    transaction: &mut T,
    key: &DueItemKey,
) -> Result<Option<i64>, StoreFailure>
where
    <T::Database as Database>::Arguments: IntoArguments<T::Database>,
    i64: Type<T::Database> + for<'r> Decode<'r, T::Database>,
    String: Type<T::Database> + for<'q> Encode<'q, T::Database>,
    for<'r> &'r str: ColumnIndex<<T::Database as Database>::Row>,
{
    macro_rules! bind {
        ($file:literal, $($arg:expr),+) => {
            sqlx::query_as::<T::Database, StoredDueOccurrence>(include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"), "/", $file
            )))$(.bind($arg))+
        };
    }
    let found = due_item_occurrence_query!(bind, key.kind.tag().to_owned(), key.subject.0.clone())
        .fetch_optional(transaction.executor())
        .await
        .map_err(|_| StoreFailure::Unavailable)?;
    Ok(found.and_then(|row| row.occurrence_ms))
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "due_item_lookup_test.rs"]
mod tests;
