use super::{
    Arc, CancellationToken, Duration, JoinSet, LoopbackProtocolConnectionHandler,
    LoopbackRouterRuntime, LoopbackRouterRuntimeError, TaskTracker, WithSubscriber,
    current_unix_seconds, store_connection_join_error, store_optional_connection_join_error,
    supervise_detached_connection_handler,
};
#[cfg(test)]
use super::{AsyncHttpAffinityOwnerRecorder, LoopbackConnectionErrorReporter};
use crate::server::runtime_lifecycle::handle_connection_join_result;

impl LoopbackRouterRuntime {
    /// Serves a bounded number of HTTP/SSE connections.
    #[cfg(test)]
    pub fn serve_http_connections(
        &self,
        max_connections: usize,
    ) -> Result<usize, LoopbackRouterRuntimeError> {
        self.serve_protocol_connections(max_connections)
    }

    /// Serves a bounded number of HTTP/SSE or WebSocket connections.
    pub fn serve_protocol_connections(
        &self,
        max_connections: usize,
    ) -> Result<usize, LoopbackRouterRuntimeError> {
        self.runtime
            .as_ref()
            .ok_or_else(|| {
                LoopbackRouterRuntimeError::TokioRuntime(std::io::Error::other(
                    "router runtime unavailable",
                ))
            })?
            .block_on(
                self.serve_protocol_connections_async(max_connections, None)
                    .with_subscriber(self.caller_dispatcher.clone()),
            )
    }

    /// Serves HTTP/SSE or WebSocket connections until the bound or cancellation.
    pub fn serve_protocol_connections_until_cancelled(
        &self,
        max_connections: usize,
        shutdown: CancellationToken,
    ) -> Result<usize, LoopbackRouterRuntimeError> {
        self.runtime
            .as_ref()
            .ok_or_else(|| {
                LoopbackRouterRuntimeError::TokioRuntime(std::io::Error::other(
                    "router runtime unavailable",
                ))
            })?
            .block_on(
                self.serve_protocol_connections_async(max_connections, Some(shutdown))
                    .with_subscriber(self.caller_dispatcher.clone()),
            )
    }

    #[cfg(test)]
    #[must_use]
    pub fn with_connection_error_reporter(
        mut self,
        reporter: Arc<dyn LoopbackConnectionErrorReporter>,
    ) -> Self {
        self.connection_error_reporter = reporter;
        self
    }

    #[cfg(test)]
    #[must_use]
    pub(crate) fn with_credential_refresh_shutdown_drain(mut self, limit: Duration) -> Self {
        self.credential_refresh_shutdown_drain = limit;
        self
    }

    #[cfg(test)]
    #[must_use]
    pub(crate) fn with_test_claude_refresh_client<C>(mut self, refresh_client: C) -> Self
    where
        C: codex_router_auth::resolver::CredentialRefreshClient + Clone + Send + Sync + 'static,
    {
        self.credential_factory
            .set_test_claude_refresh_client(refresh_client);
        self
    }

    #[cfg(test)]
    #[must_use]
    pub fn with_affinity_owner_recorder(
        mut self,
        recorder: Arc<dyn AsyncHttpAffinityOwnerRecorder>,
    ) -> Self {
        self.affinity_owner_recorder = recorder;
        self
    }

    pub(in crate::server) async fn serve_protocol_connections_async(
        &self,
        max_connections: usize,
        shutdown: Option<CancellationToken>,
    ) -> Result<usize, LoopbackRouterRuntimeError> {
        let mut handled_connections = 0_usize;
        let mut handlers = JoinSet::new();
        let mut first_connection_error = None;
        let session_shutdown = shutdown.clone().unwrap_or_default();
        let affinity_record_tasks = TaskTracker::new();
        let connection_handler =
            Arc::new(self.protocol_connection_handler(
                session_shutdown.clone(),
                affinity_record_tasks.clone(),
            ));
        while handled_connections < max_connections {
            let stream = if let Some(shutdown) = shutdown.as_ref() {
                loop {
                    tokio::select! {
                        biased;
                        () = shutdown.cancelled() => break None,
                        joined = handlers.join_next(), if !handlers.is_empty() => {
                            if max_connections == usize::MAX {
                                if let Some(result) = joined
                                    && let Err(error) = handle_connection_join_result(result)
                                {
                                    self.connection_error_reporter.report_connection_error(
                                        &crate::server::loopback_connection_diagnostic(&error).render());
                                }
                            } else if store_optional_connection_join_error(
                                &mut first_connection_error,
                                joined,
                            ) {
                                session_shutdown.cancel();
                                break None;
                            }
                        }
                        accepted = self.server.listener.accept() => {
                            let (stream, _peer_addr) = accepted.map_err(LoopbackRouterRuntimeError::Accept)?;
                            break Some(stream);
                        }
                    }
                }
            } else {
                loop {
                    tokio::select! {
                        joined = handlers.join_next(), if !handlers.is_empty() => {
                            if store_optional_connection_join_error(
                                &mut first_connection_error,
                                joined,
                            ) {
                                session_shutdown.cancel();
                                break None;
                            }
                        }
                        accepted = self.server.listener.accept() => {
                            let (stream, _peer_addr) = accepted.map_err(LoopbackRouterRuntimeError::Accept)?;
                            break Some(stream);
                        }
                    }
                }
            };
            let Some(stream) = stream else {
                break;
            };
            let handler_context = Arc::clone(&connection_handler);
            let handler = async move { handler_context.handle_hyper_connection(stream).await }
                .with_subscriber(self.caller_dispatcher.clone());
            if max_connections == usize::MAX && shutdown.is_none() {
                supervise_detached_connection_handler(
                    tokio::spawn(handler),
                    Arc::clone(&self.connection_error_reporter),
                );
            } else {
                handlers.spawn(handler);
            }
            handled_connections += 1;
            self.enqueue_runtime_maintenance_hints(
                self.fixed_now_unix_seconds
                    .unwrap_or_else(|| current_unix_seconds().unwrap_or(0)),
            );
        }

        if first_connection_error.is_some()
            || matches!(shutdown.as_ref(), Some(shutdown) if shutdown.is_cancelled())
        {
            session_shutdown.cancel();
        }

        // Leave the write queues their full two seconds inside Host's ten-second stop window.
        let drain_connections = async {
            while let Some(joined) = handlers.join_next().await {
                store_connection_join_error(&mut first_connection_error, joined);
            }
        };
        if !finish_on_shutdown(&session_shutdown, Duration::from_secs(3), drain_connections).await {
            handlers.shutdown().await;
        }
        affinity_record_tasks.close();
        if !finish_on_shutdown(
            &session_shutdown,
            Duration::from_secs(1),
            affinity_record_tasks.wait(),
        )
        .await
        {
            tracing::warn!("affinity record drain timed out");
        }
        let refresh = async {
            if !self
                .credential_factory
                .drain_refresh_tasks(self.credential_refresh_shutdown_drain)
                .await
            {
                tracing::warn!(
                    "credential refresh drain timed out; unresolved claims remain authoritative"
                );
            }
        };
        if !finish_on_shutdown(&session_shutdown, Duration::from_secs(1), refresh).await {
            tracing::warn!("shutdown interrupted credential refresh drain");
        }
        self.db_write_actor.shutdown().await;
        if !finish_on_shutdown(
            &session_shutdown,
            Duration::from_secs(1),
            self.maintenance_actor.shutdown(),
        )
        .await
        {
            tracing::warn!("maintenance shutdown timed out");
        }

        match first_connection_error {
            Some(error) => Err(error),
            None => Ok(handled_connections),
        }
    }

    pub(in crate::server) fn protocol_connection_handler(
        &self,
        session_shutdown: CancellationToken,
        affinity_record_tasks: TaskTracker,
    ) -> LoopbackProtocolConnectionHandler {
        LoopbackProtocolConnectionHandler {
            credential_state_store: self.credential_state_store.clone(),
            provider_error_state_store: self.provider_error_state_store.clone(),
            selection_state_store: self.selection_state_store.clone(),
            credential_store_availability: self.credential_store_availability,
            credential_factory: self.credential_factory.clone(),
            affinity_secret_provider: self.affinity_secret_provider.clone(),
            affinity_owner_recorder: Arc::clone(&self.affinity_owner_recorder),
            affinity_record_tasks,
            auth_gate: self.auth_gate.clone(),
            claude_edge_auth_gate: self.claude_edge_auth_gate.clone(),
            claude_edge_runtime_config: self.claude_edge_runtime_config.clone(),
            local_model_authentication_required: self.local_model_authentication_required,
            upstream: self.upstream.clone(),
            upstream_endpoint: self.upstream_endpoint.clone(),
            websocket_revocations: self.websocket_revocations.clone(),
            audit_sink: self.audit_sink.clone(),
            weighted_selectors: Arc::clone(&self.weighted_selectors),
            account_holds: Arc::clone(&self.account_holds),
            active_reservations: Arc::clone(&self.active_reservations),
            selection_reservation_lock: Arc::clone(&self.selection_reservation_lock),
            session_affinity_cache: Arc::clone(&self.session_affinity_cache),
            claude_five_hour_reserve_percent: self.claude_five_hour_reserve_percent,
            runtime_exhaustions: Arc::clone(&self.runtime_exhaustions),
            route_band_queue_health: Arc::clone(&self.route_band_queue_health),
            db_write_actor: self.db_write_actor.clone(),
            fixed_now_unix_seconds: self.fixed_now_unix_seconds,
            session_shutdown,
        }
    }
}

// A bounded serve may reach its connection count before the signal arrives.
// Start the budget only when cancelled, even during an existing drain.
async fn finish_on_shutdown(
    shutdown: &CancellationToken,
    grace: Duration,
    operation: impl Future<Output = ()>,
) -> bool {
    tokio::pin!(operation);
    tokio::select! {
        () = &mut operation => true,
        () = shutdown.cancelled() => tokio::time::timeout(grace, operation).await.is_ok(),
    }
}
