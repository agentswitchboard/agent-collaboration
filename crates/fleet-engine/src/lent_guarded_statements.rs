//! Run an owner's planned guarded statements on a transaction another owner already lent.
//!
//! A planner that returns `GuardedStatement`s (a queued mail message, an attempt clear) can then
//! join the lending owner's transaction instead of a separate batch, so both owners' rows commit
//! or roll back together.
use central_storage::{GuardedStatement, SqlValue, StoreFailure};
use fleet_lent_transaction::CentralTransaction;
use fleet_runtime_ports::workspace_decode_error::corrupt;

/// Execute each statement in order on `transaction`, holding it to its row expectation. A
/// statement whose guard no longer holds affects an unexpected number of rows and fails the
/// transaction as corrupt, so the caller rolls everything back.
pub async fn apply_guarded_statements<T: CentralTransaction>(
    transaction: &mut T,
    statements: Vec<GuardedStatement>,
) -> Result<(), StoreFailure>
where
    <T::Database as sqlx::Database>::Arguments: sqlx::IntoArguments<T::Database>,
    String: sqlx::Type<T::Database> + for<'q> sqlx::Encode<'q, T::Database>,
    Option<String>: sqlx::Type<T::Database> + for<'q> sqlx::Encode<'q, T::Database>,
    i64: sqlx::Type<T::Database> + for<'q> sqlx::Encode<'q, T::Database>,
{
    for guarded in statements {
        let mut query = sqlx::query::<T::Database>(guarded.statement.sql);
        for arg in guarded.statement.args {
            query = match arg {
                SqlValue::Text(value) => query.bind(value),
                SqlValue::Integer(value) => query.bind(value.get()),
                SqlValue::Null => query.bind(None::<String>),
                SqlValue::Blob(_) => return Err(corrupt("guarded_statement.bind")),
            };
        }
        let result = query
            .execute(transaction.executor())
            .await
            .map_err(|_| StoreFailure::Unavailable)?;
        if !guarded.expect.admits(T::rows_affected(result)) {
            return Err(corrupt("guarded_statement.rows_affected"));
        }
    }
    Ok(())
}
