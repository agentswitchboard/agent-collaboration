use super::{
    AttachmentGeneration, CancellationToken, Duration, ProviderSessionRegistration, SessionRef,
    TaskTracker,
};

impl ProviderSessionRegistration {
    pub(crate) async fn start_side_recovery<F: Future<Output = ()> + Send>(
        &self,
        stop: CancellationToken,
        tasks: &TaskTracker,
        retire: impl Fn(SessionRef) -> F + Send + Sync + 'static,
    ) {
        self.run_side_recovery(stop, tasks, retire, |_| {}).await
    }

    pub(super) async fn run_side_recovery<F: Future<Output = ()> + Send>(
        &self,
        stop: CancellationToken,
        tasks: &TaskTracker,
        retire: impl Fn(SessionRef) -> F + Send + Sync + 'static,
        observe_wait: impl Fn(Option<Duration>) + Send + Sync + 'static,
    ) {
        let (wake, mut restart_pending, mut cleanup) = {
            let mut store = self.store.lock().await;
            let restart = store.restart_side_follows(self.now_ms()).await;
            if let Err(error) = &restart {
                tracing::warn!(%error,"retrying failed side restart in background");
            }
            let due = store
                .sweep_side_sessions(self.now_ms())
                .await
                .unwrap_or_else(|error| {
                    tracing::warn!(%error,"retrying failed side sweep in background");
                    Vec::new()
                });
            (store.side_wake(), restart.is_err(), due)
        };
        let owner = self.clone();
        tasks.spawn(async move {
            let mut links = owner.calls.subscribe_registered_link();
            let run = async {
                let mut retry_seconds = 0_u64;
                loop {
                    if restart_pending {
                        restart_pending = owner
                            .store
                            .lock()
                            .await
                            .restart_side_follows(owner.now_ms())
                            .await
                            .is_err();
                    }
                    let mut retry = restart_pending;
                    match owner
                        .store
                        .lock()
                        .await
                        .sweep_side_sessions(owner.now_ms())
                        .await
                    {
                        Ok(mut due) => cleanup.append(&mut due),
                        Err(_) => retry = true,
                    }
                    let mut pending = Vec::new();
                    for target in cleanup.drain(..) {
                        retire(target.clone()).await;
                        if owner
                            .archive_session(&target, AttachmentGeneration::INITIAL)
                            .await
                            .is_err()
                        {
                            pending.push(target);
                        }
                    }
                    cleanup = pending;
                    retry |= !cleanup.is_empty();
                    if owner.registered_link().is_ok() {
                        let rows = owner.store.lock().await.pending_side_keeps().await;
                        match rows {
                            Ok(rows) => {
                                for target in rows {
                                    if !matches!(owner.try_side_keep(&target).await, Ok(true)) {
                                        retry = true;
                                    }
                                }
                            }
                            Err(_) => retry = true,
                        }
                    }
                    let expiry = match owner.store.lock().await.next_side_expiry_ms().await {
                        Ok(expiry) => expiry,
                        Err(_) => {
                            retry = true;
                            None
                        }
                    };
                    retry_seconds = if retry {
                        (retry_seconds * 2).clamp(1, 60)
                    } else {
                        0
                    };
                    let wait = recovery_wait(expiry, owner.now_ms(), retry_seconds);
                    observe_wait(wait);
                    let timer = async {
                        match wait {
                            Some(delay) => owner.clock.sleep_for(delay).await,
                            None => std::future::pending::<()>().await,
                        }
                    };
                    tokio::select! {
                        ()=wake.notified()=>retry_seconds=0,
                        result=links.changed()=>{if result.is_err(){break;} retry_seconds=0;},
                        ()=timer=>{}
                    }
                }
            };
            tokio::select! {()=stop.cancelled()=>{},()=run=>{}}
        });
    }
}

fn recovery_wait(expiry: Option<i64>, now: i64, retry_seconds: u64) -> Option<Duration> {
    let due = expiry
        .map(|ms| Duration::from_millis(u64::try_from(ms.saturating_sub(now)).unwrap_or_default()));
    if retry_seconds == 0 {
        return due;
    }
    // A failed sweep may leave an overdue head. Never spin on it or delay an earlier future expiry.
    let retry = Duration::from_secs(retry_seconds);
    Some(
        due.filter(|delay| !delay.is_zero())
            .map_or(retry, |delay| delay.min(retry)),
    )
}
