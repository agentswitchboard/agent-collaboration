//! Physical crash cuts on the statement-batch commit, in test-support bundles
//! only.
//!
//! An owner armed with a cut runs its next non-empty batch through
//! [`run_batch_at_armed_cut`]. That batch stops on a `TEST_APPROVAL_CRASH_CUT`
//! fetch, either inside the open Durable Object storage transaction with every
//! statement applied, or once that transaction has committed and before its
//! outcome is returned. The fixture answers `204` only to let an uncut control
//! continue. A crash-cut run is killed with OS `SIGKILL` while it waits; any
//! other answer fails the batch, so a cut that was not held is never mistaken
//! for one that was.
use super::{AlarmPolicy, BatchStop, batch_receipt, run_in_transaction};
use crate::store_wire::OwnedBatch;
use central_storage::{BatchOutcome, StoreFailure};
use serde::{Deserialize, Serialize};
use sqlx_durable_object::DoConnection;
use std::sync::{Arc, Mutex, PoisonError};
use worker::{
    Env, Fetcher,
    send::{SendFuture, SendWrapper},
};

/// The Node fixture's barrier service; absent in every other bundle use.
const CRASH_CUT_BINDING: &str = "TEST_APPROVAL_CRASH_CUT";
/// The barrier's answer that lets a held control continue its commit.
const CONTINUE_STATUS: u16 = 204;

/// The Workspace store object's route that arms its own next batch.
pub(crate) const WORKSPACE_ARM_PATH: &str = "/test/approval-crash-cut";

/// Where an armed owner's next batch stops.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum StoreCrashCut {
    /// Every statement applied inside the open storage transaction.
    BeforeCommit,
    /// The storage transaction committed; the outcome is withheld.
    AfterCommit,
}

impl StoreCrashCut {
    const fn path(self) -> &'static str {
        match self {
            Self::BeforeCommit => "before-commit",
            Self::AfterCommit => "after-commit",
        }
    }
}

/// One owner's armed cut, taken by its next non-empty batch.
#[derive(Clone, Default)]
pub(crate) struct StoreCrashCutSlot(Arc<Mutex<Option<StoreCrashCut>>>);

impl StoreCrashCutSlot {
    /// Arms `cut`, refusing a bundle that was started without the barrier.
    pub(crate) fn arm(&self, env: &Env, cut: StoreCrashCut) -> worker::Result<()> {
        env.service(CRASH_CUT_BINDING)?;
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(cut);
        Ok(())
    }

    fn take(&self) -> Option<StoreCrashCut> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).take()
    }
}

/// Runs `batch` as [`super::run_batch`] does, holding it at the cut armed in
/// `slot` when one is armed and the batch writes.
pub(crate) async fn run_batch_at_armed_cut(
    connection: &DoConnection,
    batch: OwnedBatch,
    policy: AlarmPolicy,
    slot: &StoreCrashCutSlot,
    env: &Env,
) -> Result<BatchOutcome, StoreFailure> {
    let armed = if batch.statements.is_empty() {
        None
    } else {
        slot.take()
    };
    let Some(cut) = armed else {
        return super::run_batch(connection, batch, policy).await;
    };
    let barrier = SendWrapper::new(
        env.service(CRASH_CUT_BINDING)
            .map_err(|_| StoreFailure::Unavailable)?,
    );
    let (inside, outside) = match cut {
        StoreCrashCut::BeforeCommit => (Some(barrier), None),
        StoreCrashCut::AfterCommit => (None, Some(barrier)),
    };
    let outcome = connection
        .transaction(move |transaction| async move {
            let applied = run_in_transaction(&transaction, batch, policy).await?;
            if let Some(barrier) = inside {
                hold(&barrier, cut).await.map_err(BatchStop::Failed)?;
            }
            Ok(applied)
        })
        .await;
    if let (Some(barrier), Ok(_)) = (outside, &outcome) {
        hold(&barrier, cut).await?;
    }
    batch_receipt(outcome)
}

/// Waits on the barrier; only its continue answer lets the batch go on.
async fn hold(barrier: &SendWrapper<Fetcher>, cut: StoreCrashCut) -> Result<(), StoreFailure> {
    let url = format!("https://approval-crash-cut.test/{}", cut.path());
    match SendFuture::new(barrier.fetch(url, None)).await {
        Ok(response) if response.status().as_u16() == CONTINUE_STATUS => Ok(()),
        Ok(_) | Err(_) => {
            worker::console_warn!("statement crash cut released without continue: {cut:?}");
            Err(StoreFailure::Unavailable)
        }
    }
}
