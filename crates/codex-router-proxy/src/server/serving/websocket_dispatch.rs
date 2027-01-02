use super::{
    Arc, AsyncAccountSelectorRuntimeState, AsyncHttpBodyError,
    AsyncRepositoryBackedAccountSelector, AsyncSqliteProviderErrorObserver, AsyncWebSocketTunnel,
    AuditRouteKind, BodyExt, BoxBody, Bytes, DEFAULT_ACCOUNT_HOLD_COOLDOWN_SECONDS, HttpRequest,
    HttpResponse, Incoming, Infallible, LocalAuthError, LoopbackProtocolConnectionHandler,
    LoopbackRouterRuntimeError, Method, RouteBand, RouteClass, RuntimeAccountAdmissionAssessor,
    SharedUpgradeTasks, SocketAddr, SqliteActiveClientLeaseReporter, StatusCode,
    StderrAuditFailureReporter, TransportKind, WebSocketHandshakeRequest, WebSocketProtocolRouter,
    append_audit_event_with_reporter, classify_route, empty_response,
    extract_presented_local_token_from_request, has_forbidden_websocket_subprotocol_auth_carrier,
    header_value, local_auth_rejection_audit_event, path_without_query, router_websocket_config,
    sanitize_error_for_log, sanitize_route_path_for_log, websocket_handshake_from_hyper_headers,
    websocket_runtime_error_kind,
};

impl LoopbackProtocolConnectionHandler {
    pub(in crate::server) async fn handle_hyper_websocket_request(
        self: Arc<Self>,
        mut request: HttpRequest<Incoming>,
        upgrade_tasks: SharedUpgradeTasks,
        local_peer_addr: Option<SocketAddr>,
    ) -> HttpResponse<BoxBody<Bytes, AsyncHttpBodyError>> {
        let path = request
            .uri()
            .path_and_query()
            .map_or("/", http::uri::PathAndQuery::as_str)
            .to_owned();
        let handshake = websocket_handshake_from_hyper_headers(request.headers());
        if let Some(response) = self.preflight_hyper_websocket_request(&request, &path) {
            return response;
        }
        let (upgrade_response, websocket) =
            match hyper_tungstenite::upgrade(&mut request, Some(router_websocket_config())) {
                Ok(upgrade) => upgrade,
                Err(_error) => return empty_response(StatusCode::BAD_REQUEST),
            };
        let task_context = Arc::clone(&self);
        let upgrade_task = tokio::spawn(async move {
            match websocket.await {
                Ok(local_websocket) => {
                    Box::pin(task_context.handle_hyper_websocket_upgraded(
                        local_websocket,
                        handshake,
                        path,
                        local_peer_addr,
                    ))
                    .await
                }
                Err(error) => Err(LoopbackRouterRuntimeError::WebSocket(
                    crate::websocket::WebSocketTunnelError::Transport(error),
                )),
            }
        });
        upgrade_tasks.lock().await.push(upgrade_task);

        upgrade_response.map(|body| {
            body.map_err(|never: Infallible| -> AsyncHttpBodyError { match never {} })
                .boxed()
        })
    }

    pub(in crate::server) async fn handle_hyper_websocket_upgraded(
        self: Arc<Self>,
        local_websocket: hyper_tungstenite::HyperWebsocketStream,
        handshake: WebSocketHandshakeRequest,
        path: String,
        local_peer_addr: Option<SocketAddr>,
    ) -> Result<(), LoopbackRouterRuntimeError> {
        let selection_runtime_state =
            AsyncAccountSelectorRuntimeState::new_with_selection_lock_and_affinity_cache(
                Arc::clone(&self.weighted_selectors),
                Arc::clone(&self.account_holds),
                Arc::clone(&self.active_reservations),
                Arc::clone(&self.runtime_exhaustions),
                Arc::clone(&self.route_band_queue_health),
                Arc::clone(&self.selection_reservation_lock),
                Arc::clone(&self.session_affinity_cache),
            );
        let account_admission_assessor = RuntimeAccountAdmissionAssessor::new(
            self.selection_state_store.clone(),
            &selection_runtime_state,
            self.runtime_clock(),
        );
        let selector = AsyncRepositoryBackedAccountSelector::new_with_runtime_dependencies(
            &self.selection_state_store,
            selection_runtime_state,
            DEFAULT_ACCOUNT_HOLD_COOLDOWN_SECONDS,
            self.runtime_clock(),
        )
        .with_claude_five_hour_reserve_percent(self.claude_five_hour_reserve_percent)
        .with_active_client_lease_reporter(Arc::new(SqliteActiveClientLeaseReporter::new(
            self.db_write_actor.clone(),
            self.runtime_clock(),
        )))
        .with_claude_affinity_writer(&self.provider_error_state_store)
        .with_session_affinity_writer(self.db_write_actor.clone());
        let credential_resolver = self
            .credential_factory
            .resolver_for_state(self.credential_state_store.clone());
        let protocol_router = WebSocketProtocolRouter::new();
        let tunnel = if let Some(audit_sink) = &self.audit_sink {
            AsyncWebSocketTunnel::new_with_audit_sink(
                &self.auth_gate,
                &selector,
                &credential_resolver,
                &protocol_router,
                audit_sink,
            )
        } else {
            AsyncWebSocketTunnel::new(
                &self.auth_gate,
                &selector,
                &credential_resolver,
                &protocol_router,
            )
        }
        .with_revocation_registry(self.websocket_revocations.clone())
        .with_account_admission_assessor(Arc::new(account_admission_assessor))
        .with_session_shutdown(self.session_shutdown.clone())
        .with_affinity_secret_provider(&self.affinity_secret_provider)
        .with_async_affinity_owner_recorder(Arc::clone(&self.affinity_owner_recorder))
        .with_affinity_owner_task_tracker(self.affinity_record_tasks.clone())
        .with_provider_error_observer(Arc::new(
            AsyncSqliteProviderErrorObserver::new(
                self.provider_error_state_store.clone(),
                self.selection_state_store.clone(),
                Arc::clone(&self.active_reservations),
                Arc::clone(&self.runtime_exhaustions),
                Arc::clone(&self.route_band_queue_health),
                self.db_write_actor.clone(),
            )
            .with_manual_pins(
                self.session_affinity_cache.clone(),
                self.affinity_record_tasks.clone(),
                self.runtime_clock(),
            ),
        ))
        .with_local_peer_addr(local_peer_addr);
        let upstream_url = self.upstream_endpoint.websocket_url_for_path(&path);
        {
            crate::telemetry::record_websocket_event(RouteBand::Responses.as_str(), "open");
            let open_span = tracing::info_span!(
                "codex_router.websocket_open",
                route.path = sanitize_route_path_for_log(&path),
                peer.present = local_peer_addr.is_some(),
            );
            let _open_span_guard = open_span.enter();
            tracing::info!(
                route.path = sanitize_route_path_for_log(&path),
                peer.present = local_peer_addr.is_some(),
                "codex_router.websocket_open"
            );
        }
        let result = tunnel
            .handle_upgraded_connection(local_websocket, handshake, upstream_url.as_str())
            .await
            .map_err(LoopbackRouterRuntimeError::WebSocket);
        match &result {
            Ok(()) => {
                crate::telemetry::record_websocket_event(RouteBand::Responses.as_str(), "closed");
                let span = tracing::info_span!(
                    "codex_router.websocket_closed",
                    route.path = sanitize_route_path_for_log(&path),
                );
                let _span_guard = span.enter();
                tracing::info!(
                    route.path = sanitize_route_path_for_log(&path),
                    "codex_router.websocket_closed"
                );
            }
            Err(error) => {
                crate::telemetry::record_websocket_event(RouteBand::Responses.as_str(), "failed");
                let span = tracing::warn_span!(
                    "codex_router.websocket_failed",
                    route.path = sanitize_route_path_for_log(&path),
                    error.kind = websocket_runtime_error_kind(error),
                    error = %sanitize_error_for_log(error),
                );
                let _span_guard = span.enter();
                tracing::warn!(
                    route.path = sanitize_route_path_for_log(&path),
                    error.kind = websocket_runtime_error_kind(error),
                    error = %sanitize_error_for_log(error),
                    "codex_router.websocket_failed"
                );
            }
        }
        result
    }

    pub(in crate::server) fn preflight_hyper_websocket_request(
        &self,
        request: &HttpRequest<Incoming>,
        path: &str,
    ) -> Option<HttpResponse<BoxBody<Bytes, AsyncHttpBodyError>>> {
        let subprotocol = header_value(request.headers(), "sec-websocket-protocol");
        let router_token = header_value(request.headers(), "x-codex-router-token");
        let authorization = header_value(request.headers(), "authorization");
        let cookie = header_value(request.headers(), "cookie");
        let presented_token = if subprotocol
            .as_deref()
            .is_some_and(has_forbidden_websocket_subprotocol_auth_carrier)
        {
            Err(LocalAuthError::Wrong)
        } else {
            extract_presented_local_token_from_request(
                router_token.as_deref(),
                authorization.as_deref(),
                cookie.as_deref(),
                path,
                &[],
                false,
            )
        };
        let presented_token = match presented_token {
            Ok(presented_token) => presented_token,
            Err(reason) => {
                self.emit_websocket_local_auth_rejection(reason);
                return Some(empty_response(StatusCode::UNAUTHORIZED));
            }
        };
        if let Err(reason) = self.auth_gate.authorize(presented_token) {
            self.emit_websocket_local_auth_rejection(reason);
            return Some(empty_response(StatusCode::UNAUTHORIZED));
        }
        match classify_route(Method::Post, path_without_query(path), true) {
            RouteClass::Supported(_) => None,
            RouteClass::Rejected { .. } => Some(empty_response(StatusCode::NOT_FOUND)),
        }
    }

    pub(in crate::server) fn emit_websocket_local_auth_rejection(&self, reason: LocalAuthError) {
        if let Some(audit_sink) = &self.audit_sink {
            let event = local_auth_rejection_audit_event(
                TransportKind::WebSocket,
                AuditRouteKind::ResponsesWebSocket,
                reason,
            );
            append_audit_event_with_reporter(audit_sink, &event, &StderrAuditFailureReporter);
        }
    }
}
