//! The shared write gate and serialized custody transaction on one SQLite file.
use super::ObjectStorage;
use central_storage::{ReadOutcome, Statement, StoreFailure};
use collaboration_central_core::kek_ledger::{SerializedStoreTx, SerializedTxWork};
use fleet_store_sqlx::{execute_lent_statement, read_lent_statement};
use std::ops::ControlFlow;
use tokio::sync::MutexGuard;
#[cfg(feature = "test-support")]
use tokio::sync::watch;
impl ObjectStorage {
    /// Inject AppliedAnswerLost after the next serialized commit, never on rollback.
    #[cfg(feature = "test-support")]
    pub fn lose_next_serialized_answer(&self) {
        self.lose_serialized_answer
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    pub(crate) async fn run_serialized_transaction<Applied, Rejected, Work>(
        &self,
        work: Work,
    ) -> Result<ControlFlow<Rejected, Applied>, StoreFailure>
    where
        Applied: Send + 'static,
        Rejected: Send + 'static,
        Work: SerializedTxWork<Applied, Rejected>,
    {
        let _order = self.lock_batch_order().await;
        let store = self.opened().await?;
        let result = store
            .run_transaction(async move |connection| {
                let mut tx = SqliteSerializedTx(connection);
                work.run(&mut tx).await
            })
            .await?;
        #[cfg(feature = "test-support")]
        if result.is_continue()
            && self
                .lose_serialized_answer
                .swap(false, std::sync::atomic::Ordering::SeqCst)
        {
            return Err(StoreFailure::AnswerLost);
        }
        Ok(result)
    }

    pub(super) async fn lock_batch_order(&self) -> MutexGuard<'_, ()> {
        #[cfg(not(feature = "test-support"))]
        {
            self.batch_order.lock().await
        }
        #[cfg(feature = "test-support")]
        {
            use std::future::Future;
            let mut acquisition = std::pin::pin!(self.batch_order.lock());
            let mut waiting = None;
            std::future::poll_fn(|context| match acquisition.as_mut().poll(context) {
                std::task::Poll::Pending => {
                    // Report only a genuinely pending acquisition, never an uncontended try.
                    waiting.get_or_insert_with(|| BatchWaiter::enter(self.batch_waiting.clone()));
                    std::task::Poll::Pending
                }
                ready @ std::task::Poll::Ready(_) => ready,
            })
            .await
        }
    }
}
#[cfg(feature = "test-support")]
struct BatchWaiter(watch::Sender<usize>);

#[cfg(feature = "test-support")]
impl BatchWaiter {
    fn enter(waiting: watch::Sender<usize>) -> Self {
        waiting.send_modify(|count| *count = count.saturating_add(1));
        Self(waiting)
    }
}

#[cfg(feature = "test-support")]
impl Drop for BatchWaiter {
    fn drop(&mut self) {
        self.0.send_modify(|count| *count = count.saturating_sub(1));
    }
}

struct SqliteSerializedTx<'a>(&'a mut sqlx::SqliteConnection);

impl SerializedStoreTx for SqliteSerializedTx<'_> {
    async fn read(&mut self, statement: Statement) -> Result<ReadOutcome, StoreFailure> {
        read_lent_statement(self.0, statement).await
    }

    async fn execute(&mut self, statement: Statement) -> Result<u64, StoreFailure> {
        execute_lent_statement(self.0, statement).await
    }
}
