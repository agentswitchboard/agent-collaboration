//! How a sign-in reaches the endpoint whose worker runs under the account. The accounts
//! know the endpoint only weakly, so they never keep it alive (T-0083).
use futures_util::future::BoxFuture;
use std::sync::{Arc, Mutex, PoisonError, Weak};
use switchboard_account_contracts::AccountProfileId;
use switchboard_account_controller::WorkerPoolError;

/// Runs a change of login while the account has no worker.
pub(crate) trait ChangeLogin: Send + Sync {
    fn change_login<'a>(
        &'a self,
        profile: AccountProfileId,
        change: BoxFuture<'a, ()>,
    ) -> BoxFuture<'a, Result<(), WorkerPoolError>>;
}

/// The place of one harness's endpoint. Empty until the endpoint opened, and again once
/// it is gone: then no worker runs, and a login may change at once.
#[derive(Clone, Default)]
pub(crate) struct LoginChangeSlot(Arc<Mutex<Option<Weak<dyn ChangeLogin>>>>);

impl LoginChangeSlot {
    pub(crate) fn install<T: ChangeLogin + 'static>(&self, endpoint: &Arc<T>) {
        let endpoint: Weak<T> = Arc::downgrade(endpoint);
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(endpoint);
    }

    pub(crate) async fn change<T: Send>(
        &self,
        profile: AccountProfileId,
        change: impl Future<Output = T> + Send,
    ) -> Result<T, WorkerPoolError> {
        let endpoint = self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .and_then(Weak::upgrade);
        let Some(endpoint) = endpoint else {
            return Ok(change.await);
        };
        let mut changed = None;
        let ran = endpoint
            .change_login(profile, Box::pin(async { changed = Some(change.await) }))
            .await;
        ran?;
        changed.ok_or_else(|| WorkerPoolError::Accounts("the login did not change".to_owned()))
    }
}
