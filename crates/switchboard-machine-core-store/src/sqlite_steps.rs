//! Measure a whole store call, including every statement on its connection.

use sqlx::SqliteConnection;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

pub async fn count_sqlite_steps<Store, Output>(
    store: &mut Store,
    connection: impl for<'a> AsyncFn(&'a mut Store) -> Result<&'a mut SqliteConnection, sqlx::Error>,
    call: impl AsyncFnOnce(&mut Store) -> Output,
) -> Result<(Output, usize), sqlx::Error> {
    let steps = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&steps);
    connection(store)
        .await?
        .lock_handle()
        .await?
        .set_progress_handler(1, move || {
            counter.fetch_add(1, Ordering::Relaxed);
            true
        });
    let output = call(store).await;
    connection(store)
        .await?
        .lock_handle()
        .await?
        .remove_progress_handler();
    Ok((output, steps.load(Ordering::Relaxed)))
}
