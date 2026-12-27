//! A pool can remove a worker from its live set before its connection has joined.
//! Keep the save wait reachable independently of both that set and the agent timeout.
use super::{ConnectionShutdown, account_doors::Door};
use crate::session_owner_door::SessionOwnerDoor;
use futures_util::{
    FutureExt,
    future::{BoxFuture, Shared, join_all},
};
use std::sync::{
    Arc, Mutex, PoisonError,
    atomic::{AtomicBool, Ordering},
};
use tokio_util::sync::CancellationToken;

#[derive(Default)]
pub struct ManagedDoorSaves {
    workers: Mutex<Workers>,
    endpoint_stopping: CancellationToken,
    stop_now: CancellationToken,
}

#[derive(Default)]
struct Workers {
    pending: Vec<WorkerSave>,
    drain_started: bool,
}

struct WorkerSave {
    owners: Arc<SessionOwnerDoor>,
    wait: Shared<BoxFuture<'static, ()>>,
}

impl ManagedDoorSaves {
    pub fn register(&self, door: &Door) {
        let owners = door.owners.clone();
        let stop_now = self.stop_now.clone();
        let wait = async move { owners.finish_saves(&stop_now).await }
            .boxed()
            .shared();
        self.workers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pending
            .push(WorkerSave {
                owners: door.owners.clone(),
                wait,
            });
    }

    /// Stop a worker and wait until its last records are written. `gone` hears before that
    /// that its program is gone, because another one may then start in its folder.
    pub async fn retire(&self, door: Door, join_failed: &AtomicBool, gone: impl FnOnce() + Send) {
        door.retirement.cancel();
        door.owners.finish_agent_work().await;
        if matches!(
            door.connection
                .shutdown()
                .await
                .logged(String::from(door.identity.endpoint.endpoint_id.clone())),
            ConnectionShutdown::OwnerFailedToJoin
        ) {
            join_failed.store(true, Ordering::Release);
        }
        gone();

        let (wait, drain_started) = {
            let workers = self.workers.lock().unwrap_or_else(PoisonError::into_inner);
            let Some(worker) = workers
                .pending
                .iter()
                .find(|w| Arc::ptr_eq(&door.owners, &w.owners))
            else {
                // The supervisor already took this worker's wait, including on a join timeout.
                return;
            };
            (worker.wait.clone(), workers.drain_started)
        };
        // The pool can publish the next worker while the old saves are still draining.
        // An endpoint stop takes over the same future, preserving its warning history.
        // A worker still starting at close can only be discarded, and retires here.
        tokio::select! {
            biased;
            () = self.endpoint_stopping.cancelled(), if !drain_started => return,
            () = wait => {}
        }
        self.workers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pending
            .retain(|w| !Arc::ptr_eq(&door.owners, &w.owners));
    }

    pub fn begin_endpoint_stop(&self) {
        self.endpoint_stopping.cancel();
    }

    pub async fn finish_saves(&self, stop_now: &CancellationToken) {
        let workers = {
            let mut workers = self.workers.lock().unwrap_or_else(PoisonError::into_inner);
            workers.drain_started = true;
            std::mem::take(&mut workers.pending)
        };
        let saves = join_all(workers.into_iter().map(|worker| worker.wait));
        tokio::pin!(saves);
        tokio::select! {
            biased;
            () = stop_now.cancelled() => {
                self.stop_now.cancel();
                saves.await;
            }
            _ = &mut saves => {}
        }
    }
}
