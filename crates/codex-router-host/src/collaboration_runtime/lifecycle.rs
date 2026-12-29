use super::{CancellationToken, CollaborationFailure, CollaborationRuntime, io};

impl CollaborationRuntime {
    /// The lifecycle event loop must monitor this future; listener death is not healthy readiness.
    pub async fn listener_failure(&mut self) -> CollaborationFailure {
        loop {
            let failure = tokio::select! {
                task = self.tasks.join_next() => CollaborationFailure::LocalListener(match task {
                    Some(Ok(Err(error))) => error,
                    Some(Err(_)) => io::Error::other("collaboration listener task failed"),
                    _ => io::Error::other("collaboration listener stopped unexpectedly"),
                }),
                task = self.provider_retirement_tasks.join_next(), if !self.provider_retirement_tasks.is_empty() => CollaborationFailure::LocalListener(match task {
                    Some(Ok(Ok(()))) => continue,
                    Some(Ok(Err(error))) => error,
                    Some(Err(_)) => io::Error::other("provider retirement publication task failed"),
                    None => continue,
                }),
                failure = self.collaboration_api.failure() => CollaborationFailure::LocalListener(failure),
                failure = self.session_log.writer_stopped() => CollaborationFailure::LocalListener(failure),
                failure = async {
                    match &mut self.tailscale_exposure {
                        Some(exposure) => exposure.failure().await,
                        None => std::future::pending().await,
                    }
                } => CollaborationFailure::TailnetExposure(failure),
            };
            self.manifest.take();
            if let Some(notifier) = self.helper_turn_notifier.take() {
                notifier.stop_for_router_shutdown();
            }
            self.shutdown.cancel();
            let _retire = self.publication.admission_gate().retire();
            return failure;
        }
    }
    pub async fn shutdown(self) -> io::Result<()> {
        self.shutdown_with_stop_now(&CancellationToken::new()).await
    }

    pub(crate) async fn shutdown_with_stop_now(
        mut self,
        stop_now: &CancellationToken,
    ) -> io::Result<()> {
        // Held until this stop returns, after the session log has stopped: the provider
        // sessions and the message system that own custody stop first.
        let approval_custody_until_the_log_stops = self.session_log.keep_approval_custody();
        self.manifest.take();
        if let Some(notifier) = self.helper_turn_notifier.take() {
            notifier.stop_for_router_shutdown();
        }
        // Finish writing cut-off notices while `interactive_admission`, `provider_store`,
        // `registration`, and `message_system` are still alive so `WakeSessionProof` stays valid.
        if let Some(task) = self.helper_turn_notifier_task.take() {
            let _ = task.await;
        }
        self.shutdown.cancel();
        if let Some(task) = self.restart_recovery_task.take() {
            let _ = task.await;
        }
        // Retired before the registry is revoked: once `retire` resolves, no admission of
        // this runtime can write a token file or bind a token into the retired registry.
        if let Some(admission) = self.interactive_admission.take() {
            admission.retire().await;
        }
        self.mcp_tokens.revoke_all();
        // A read can hold an account's server, and the accounts themselves.
        if let Some(reads) = self.usage_reads.take() {
            reads.abort();
            let _stopped = reads.await;
        }
        if let Some(servers) = self.managed_codex.servers() {
            servers.close();
        }
        for cache_warm in std::mem::take(&mut self.provider_cache_warms) {
            cache_warm.shutdown().await;
        }
        if let Some(runtime) = self.harness_accounts.take()
            && let Some(link) = runtime
                .account_link
                .get()
                .and_then(std::sync::Weak::upgrade)
        {
            link.shutdown().await;
        }
        if let Some(system) = self.message_system.take() {
            let report = system.close().await;
            if report != switchboard_message_system::CloseReport::Closed {
                tracing::warn!(?report, "Mac message system has unconfirmed shutdown");
            }
        }
        let mut failure = None;
        if let Some(mut exposure) = self.tailscale_exposure.take()
            && let Err(error) = exposure.shutdown().await
        {
            failure.get_or_insert(error);
        }
        if let Err(error) = self.collaboration_api.stopped().await {
            failure.get_or_insert(error);
        }
        if let Err(error) = self.publication.admission_gate().retire() {
            failure.get_or_insert(error);
        }
        if let Some(servers) = self.managed_codex.servers() {
            servers.shutdown().await;
        }
        self.managed_codex = super::managed_codex_composition::CodexCreateAccounts::Off;
        self.session_delivery_router.take();
        if let Some(route) = self.provider_delivery_route.take() {
            route.shutdown_queue().await;
        }
        while let Some(result) = self.tasks.join_next().await {
            match result {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    failure.get_or_insert(error);
                }
                Err(_) => {
                    failure.get_or_insert(io::Error::other("collaboration task shutdown failed"));
                }
            }
        }
        // The command owner's adapter holds the supervisor, hub and store: it stops first.
        if let Some(commands) = self.session_commands.take() {
            commands.stop().await;
        }
        if let Some(supervisor) = self.external_provider_supervisor.take() {
            if let Some(store) = &self.provider_store {
                crate::restart_interrupted_resumer::record_running_turns(&supervisor, store).await;
            }
            if let Err(message) = supervisor.shutdown_with_stop_now(stop_now).await {
                failure.get_or_insert(io::Error::other(message));
            }
        }
        while let Some(result) = self.provider_retirement_tasks.join_next().await {
            match result {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    failure.get_or_insert(error);
                }
                Err(_) => {
                    failure.get_or_insert(io::Error::other(
                        "provider retirement publication task failed",
                    ));
                }
            }
        }
        // Even a second stop request leaves the writer running until its current write ends.
        if let Err(error) = self.session_log.drain_then_stop(stop_now).await {
            failure.get_or_insert(error);
        }
        drop(approval_custody_until_the_log_stops);
        if let Some(task) = self.provider_retention.take()
            && task.await.is_err()
        {
            failure.get_or_insert(io::Error::other("provider retention maintenance failed"));
        }
        self.harness_setup.take();
        if let Some(task) = self.scratch_sweep.take()
            && task.await.is_err()
        {
            failure.get_or_insert(io::Error::other("scratch sweep shutdown failed"));
        }
        self.registration.take();
        if let Some(store) = self.provider_store.take() {
            match std::sync::Arc::try_unwrap(store) {
                Ok(store) => {
                    if store.into_inner().close().await.is_err() {
                        failure.get_or_insert(io::Error::other(
                            "provider operation storage close failed",
                        ));
                    }
                }
                Err(_) => {
                    failure.get_or_insert(io::Error::other(
                        "provider operation storage still owned after listener shutdown",
                    ));
                }
            }
        }
        match failure {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
}
