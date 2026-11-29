//! Own the ACP connection task, provider process, and Session admission loop.
#[cfg(any(test, feature = "test-observation"))]
use super::{AtomicU64, ExternalProviderApprovalRefusalWarning};

use super::{
    AcpRequestPayloads, AcpRequestPolicy, ActiveApprovalContext, AgentSessionClient, Arc,
    CancellationToken, Client, Duration, ExternalProviderApprovalRefusalReason,
    ExternalProviderLaunch, ExternalProviderRuntimeError, HashMap, Lines, MAX_ACP_FRAME_BYTES,
    Ordering, OwnerApprovalBindings, PermissionDispatchState, ProviderAuthStatusHandler,
    ProviderCommand, ProviderCursorCreatePlanHandler, ProviderCursorQuestionHandler,
    ProviderCursorTodoHandler, ProviderFormElicitationHandler, ProviderFrameObservation,
    ProviderRequestFallback, ProviderRequestSessionGuard, RequestPermissionRequest,
    SessionEventSink, initialize_provider_connection, provider_lifecycle_requests,
    record_permission_refusal, spawn_external_approval_dispatch,
};
impl<P: AcpRequestPayloads> AgentSessionClient<P> {
    #[expect(
        clippy::too_many_arguments,
        reason = "Passes the ACP connection inputs to the transport initializer."
    )]
    pub(super) async fn initialize_with_timeout_and_mcp_servers(
        launch: ExternalProviderLaunch,
        model_picker: crate::ProviderModelPicker,
        initialize_timeout: Duration,
        configured_mcp_servers: crate::mcp_http_server::RouterMcpServers,
        request_policy: Arc<AcpRequestPolicy<P>>,
        event_sink: Arc<dyn SessionEventSink>,
        behavior: Arc<dyn crate::ProviderBehavior>,
        clock: Arc<dyn router_clock::RuntimeClock>,
    ) -> Result<Self, ExternalProviderRuntimeError> {
        let transport = super::provider_transport::ProviderTransport::spawn(&launch)?;
        Self::initialize_over_transport(
            transport,
            launch.persistence_target,
            model_picker,
            initialize_timeout,
            configured_mcp_servers,
            request_policy,
            event_sink,
            behavior,
            clock,
        )
        .await
    }

    /// Opens the ACP connection over `transport` and initializes it.
    #[expect(
        clippy::too_many_arguments,
        reason = "The connection's inputs, passed through from the public initializers."
    )]
    pub(super) async fn initialize_over_transport(
        transport: super::provider_transport::ProviderTransport,
        persistence_target: crate::ProviderPersistenceTarget,
        model_picker: crate::ProviderModelPicker,
        initialize_timeout: Duration,
        configured_mcp_servers: crate::mcp_http_server::RouterMcpServers,
        request_policy: Arc<AcpRequestPolicy<P>>,
        event_sink: Arc<dyn SessionEventSink>,
        behavior: Arc<dyn crate::ProviderBehavior>,
        clock: Arc<dyn router_clock::RuntimeClock>,
    ) -> Result<Self, ExternalProviderRuntimeError> {
        let initialize_deadline = clock.monotonic_now().after(initialize_timeout);
        let super::provider_transport::ProviderTransport {
            writer,
            reader,
            stderr,
            mut lifetime,
        } = transport;
        let shutdown = CancellationToken::new();
        let sink_closed = CancellationToken::new();
        let client_sink_closed = sink_closed.clone();
        let retirement = CancellationToken::new();
        let frame_observation = Arc::new(ProviderFrameObservation::default());
        let task_frame_observation = Arc::clone(&frame_observation);
        let shutdown_failed = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let task_shutdown_failed = Arc::clone(&shutdown_failed);
        let listing_shutdown_failed = Arc::clone(&shutdown_failed);
        let task_shutdown = shutdown.clone();
        let connection_retirement = retirement.clone();
        let foreground_retirement = retirement.clone();
        let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
        let (admission_settled_tx, admission_settled_rx) = tokio::sync::oneshot::channel();
        let (command_tx, mut command_rx) = tokio::sync::mpsc::channel(32);
        let (owner_wire, owner_output) = crate::owner_wire::OwnerAcpWire::new(
            std::num::NonZeroUsize::new(32).unwrap_or(std::num::NonZeroUsize::MIN),
            Arc::clone(&behavior),
        );
        let owner_wire = Arc::new(owner_wire);
        #[cfg(feature = "test-observation")]
        let provider_exit_observation = Arc::clone(&owner_wire);
        #[cfg(feature = "test-observation")]
        let input_eof_control = Arc::clone(&owner_wire);
        #[cfg(feature = "test-observation")]
        let reply_test_wire = Arc::clone(&owner_wire);
        #[cfg(feature = "test-observation")]
        let fatal_callback_wire = Arc::clone(&owner_wire);
        #[cfg(feature = "test-observation")]
        let transport_end_observer = owner_wire.transport_end_observer_for_test();
        let callbacks = Arc::new(crate::owner_callback_routing::OwnerCallbackRouting::new(
            owner_wire.clone(),
        ));
        let permission_callbacks = Arc::clone(&callbacks);
        let request_routes = Arc::clone(&owner_wire);
        let auth_routes = Arc::clone(&owner_wire);
        let restore_routes = Arc::clone(&owner_wire);
        let auth_status = Arc::new(tokio::sync::RwLock::new(
            session_event_model::ProviderAuthStatus::NotReported,
        ));
        let callback_auth_status = Arc::clone(&auth_status);
        let open_auth_status = Arc::clone(&auth_status);
        let callback_event_sink = Arc::clone(&event_sink);
        let todo_state = owner_wire.cursor_plan_items();
        let connection_behavior = Arc::clone(&behavior);
        let permission_behavior = Arc::clone(&behavior);
        // The names of the Router MCP servers this connection's sessions
        // carry, known once the agent's hello says which transport it takes.
        let injected_mcp_names = Arc::new(std::sync::OnceLock::<Vec<String>>::new());
        let callback_injected_mcp_names = Arc::clone(&injected_mcp_names);
        let task_event_sink = Arc::clone(&event_sink);
        #[cfg(any(test, feature = "test-observation"))]
        let permission_request_count = Arc::new(AtomicU64::new(0));
        #[cfg(any(test, feature = "test-observation"))]
        let callback_permission_request_count = Arc::clone(&permission_request_count);
        #[cfg(any(test, feature = "test-observation"))]
        let permission_outcome = Arc::new(std::sync::atomic::AtomicU8::new(0));
        #[cfg(any(test, feature = "test-observation"))]
        let callback_permission_outcome = Arc::clone(&permission_outcome);
        let callback_interaction_port = Arc::clone(&request_policy);
        #[cfg(any(test, feature = "test-support"))]
        let malformed_approval_observer = Arc::new(std::sync::Mutex::new(None));
        #[cfg(any(test, feature = "test-support"))]
        let callback_malformed_approval_observer = Arc::clone(&malformed_approval_observer);

        let approval_contexts = Arc::new(std::sync::Mutex::new(HashMap::<
            String,
            ActiveApprovalContext<P>,
        >::new()));
        let approval_bindings = OwnerApprovalBindings::new(
            approval_contexts,
            Arc::clone(&request_policy),
            retirement.clone(),
        );
        let callback_approval_bindings = approval_bindings.clone();
        let callback_question_bindings = approval_bindings.clone();
        let callback_question_port = Arc::clone(&request_policy);
        let callback_plan_bindings = approval_bindings.clone();
        let callback_plan_port = Arc::clone(&request_policy);
        let callback_elicitation_bindings = approval_bindings.clone();
        let callback_elicitation_port = Arc::clone(&request_policy);
        let permission_refusal_reasons = Arc::new(std::sync::Mutex::new(HashMap::new()));
        let callback_permission_refusal_reasons = Arc::clone(&permission_refusal_reasons);
        let endpoint_id = Arc::new(tokio::sync::RwLock::new(None::<String>));
        let callback_endpoint_id = Arc::clone(&endpoint_id);
        #[cfg(any(test, feature = "test-observation"))]
        let approval_refusal_warnings = Arc::new(std::sync::Mutex::new(Vec::<
            ExternalProviderApprovalRefusalWarning,
        >::new()));
        #[cfg(any(test, feature = "test-observation"))]
        let callback_approval_refusal_warnings = Arc::clone(&approval_refusal_warnings);
        #[cfg(any(test, feature = "test-observation"))]
        let test_tool_calls = Arc::new(std::sync::Mutex::new(Vec::new()));
        #[cfg(any(test, feature = "test-observation"))]
        let observed_tool_calls = Arc::clone(&test_tool_calls);
        let client_clock = Arc::clone(&clock);
        let provider_behavior = Arc::clone(&behavior);
        let connection_approval_bindings = approval_bindings.clone();
        #[cfg(feature = "test-observation")]
        let connection_settled = CancellationToken::new();
        #[cfg(feature = "test-observation")]
        let mark_connection_settled = connection_settled.clone().drop_guard();
        #[cfg(feature = "test-observation")]
        let connection_drain_started = CancellationToken::new();
        #[cfg(feature = "test-observation")]
        let mark_connection_drain_started = connection_drain_started.clone();
        #[cfg(feature = "test-observation")]
        let provider_reaping_finished = CancellationToken::new();
        #[cfg(feature = "test-observation")]
        let mark_provider_reaping_finished = provider_reaping_finished.clone();
        let task = tokio::spawn(async move {
            use futures_util::StreamExt as _;
            #[cfg(feature = "test-observation")]
            let _mark_connection_settled = mark_connection_settled;
            use tokio_util::codec::{FramedRead, FramedWrite, LinesCodec};

            let stderr_task = stderr.map(|stderr| {
                tokio::spawn(crate::provider_transport_diagnostics::drain_provider_stderr(stderr))
            });
            let callback_claims =
                Arc::new(crate::provider_callback_claims::ProviderCallbackClaims::default());
            let transport_ending = CancellationToken::new();
            let outgoing = crate::provider_transport_diagnostics::ObservedProviderSink::new(
                futures_util::SinkExt::<String>::sink_map_err(
                    FramedWrite::new(writer, LinesCodec::new()),
                    std::io::Error::other,
                ),
                Arc::clone(&callback_claims),
                transport_ending.clone(),
            );
            #[cfg(feature = "test-observation")]
            let outgoing = outgoing.with_end_observer(transport_end_observer.clone());
            let incoming_frame_observation = Arc::clone(&task_frame_observation);
            #[cfg(feature = "test-observation")]
            let callback_frame_observation = Arc::clone(&task_frame_observation);
            let input_error = transport_ending.clone();
            let input_eof = transport_ending.clone();
            #[cfg(feature = "test-observation")]
            let read_error_observer = transport_end_observer.clone();
            let error_approvals = connection_approval_bindings.clone();
            let eof_approvals = connection_approval_bindings.clone();
            let incoming =
                FramedRead::new(reader, LinesCodec::new_with_max_length(MAX_ACP_FRAME_BYTES))
                    .map(move |line| {
                        if let Ok(frame) = &line {
                            crate::provider_transport_diagnostics::record_incoming_frame(frame);
                        }
                        line.map_err(|error| {
                            #[cfg(feature = "test-observation")]
                            read_error_observer.report(crate::owner_wire::TransportEnd::ReadError);
                            input_error.cancel();
                            error_approvals.stop_connection();
                            crate::provider_transport_diagnostics::record_incoming_error();
                            if matches!(
                                error,
                                tokio_util::codec::LinesCodecError::MaxLineLengthExceeded
                            ) {
                                incoming_frame_observation.record_limit_exceeded();
                            }
                            std::io::Error::other(error)
                        })
                    })
                    .filter_map(move |line| {
                        std::future::ready(match line {
                            Ok(frame) => callback_claims.incoming(frame).map(Ok),
                            Err(error) => Some(Err(error)),
                        })
                    })
                    .chain(futures_util::stream::once(async move {
                        #[cfg(feature = "test-observation")]
                        input_eof_control.before_provider_eof_for_test().await;
                        #[cfg(feature = "test-observation")]
                        transport_end_observer.report(crate::owner_wire::TransportEnd::EndOfInput);
                        input_eof.cancel();
                        eof_approvals.stop_connection();
                        Err(std::io::Error::new(
                            std::io::ErrorKind::UnexpectedEof,
                            "provider stdout closed",
                        ))
                    }));

            let (start_writer, writer_ready) = tokio::sync::oneshot::channel();
            let writer_shutdown = connection_retirement.child_token();
            // A forced outer-task abort still asks the independently owned
            // writer to drain. Normal exits also join it below.
            let _stop_writer_on_drop = writer_shutdown.clone().drop_guard();
            let writer = tokio::spawn(async move {
                let mut owner_output = owner_output;
                match writer_ready.await {
                    Ok((connection, configuration)) => {
                        owner_output
                            .run(connection, configuration, writer_shutdown, transport_ending)
                            .await;
                    }
                    Err(_) => owner_output.drain_unsent(&writer_shutdown).await,
                }
            });

            let builder = Client.builder().name("codex-router-host")
                .with_handler(ProviderRequestSessionGuard::new(request_routes))
                .with_handler(crate::owner_callback_routing::OwnerToolCallHandler::new(Arc::clone(&callbacks)))
                .with_handler(crate::owner_wire::owner_restore_update_router::OwnerRestoreUpdateRouter(restore_routes))
                .on_receive_request(
                    async move |request: RequestPermissionRequest, responder, connection| {
                        crate::provider_transport_diagnostics::record_callback_entered(crate::provider_transport_diagnostics::ProviderFrameKind::Permission);
                        #[cfg(any(test, feature = "test-observation"))]
                        callback_permission_request_count.fetch_add(1, Ordering::Relaxed);
                        if !permission_callbacks.allows_session_permission(
                            request.session_id.0.as_ref(),
                            request.tool_call.tool_call_id.0.as_ref(),
                        ) {
                            let result = responder.respond(
                                agent_client_protocol::schema::v1::RequestPermissionResponse::new(
                                    agent_client_protocol::schema::v1::RequestPermissionOutcome::Cancelled,
                                ),
                            );
                            #[cfg(any(test, feature = "test-observation"))]
                            if result.is_ok() {
                                callback_permission_outcome.store(1, Ordering::Relaxed);
                            }
                            return result;
                        }
                        let scope = permission_callbacks.current_scope(request.session_id.0.as_ref());
                        let context = callback_approval_bindings.active.lock().ok().and_then(|contexts| {
                            contexts.get(request.session_id.0.as_ref()).filter(|context| {
                                scope.is_some_and(|(run, turn)| {
                                    context.incarnation == run.incarnation
                                        && context.generation == run.generation
                                        && context.turn == Some(turn)
                                })
                            }).cloned()
                        });
                        // The Router's own MCP tools answer without a person (D84).
                        if let Some(context) = context.as_ref()
                            && scope.is_some()
                            && let Some(option) = crate::router_mcp_tool_allowance::router_mcp_tool_allowance(
                                &request.tool_call,
                                &request.options,
                                callback_injected_mcp_names.get().map_or(&[][..], Vec::as_slice),
                                permission_behavior.as_ref(),
                            )
                        {
                            use agent_client_protocol::schema::v1::{
                                RequestPermissionOutcome, RequestPermissionResponse, SelectedPermissionOutcome,
                            };
                            if let Some(guard) = context.track_response("session/request_permission", responder.id(), responder.cancellation()) {
                                let selected = RequestPermissionResponse::new(
                                    RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new(option)),
                                );
                                let declined = RequestPermissionResponse::new(RequestPermissionOutcome::Cancelled);
                                return guard.commit(|open| responder.respond(if open { selected } else { declined }));
                            }
                            return responder.respond(RequestPermissionResponse::new(RequestPermissionOutcome::Cancelled));
                        }
                        // A scoped grant can answer without sending the request to a person.
                        if let Some(context) = context.as_ref()
                            && let Some(scope) = scope
                            && let Some(permission) = crate::in_folder_allowance::InFolderPermission::from_offer(
                                &request.tool_call, &request.options, &|action, title| {
                                    permission_behavior.stated_permission_target(action, title)
                                },
                            )
                            && let Some(option) = permission_callbacks.select_in_folder_permission(
                                request.session_id.0.as_ref(),
                                request.tool_call.tool_call_id.0.as_ref(),
                                scope,
                                permission,
                            )
                        {
                            use agent_client_protocol::schema::v1::{
                                RequestPermissionOutcome, RequestPermissionResponse, SelectedPermissionOutcome,
                            };
                            if let Some(guard) = context.track_response("session/request_permission", responder.id(), responder.cancellation()) {
                                let selected = RequestPermissionResponse::new(
                                    RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new(option)),
                                );
                                let declined = RequestPermissionResponse::new(RequestPermissionOutcome::Cancelled);
                                return guard.commit(|open| responder.respond(if open { selected } else { declined }));
                            }
                            return responder.respond(RequestPermissionResponse::new(RequestPermissionOutcome::Cancelled));
                        }
                        let dispatch_state = PermissionDispatchState {
                            request_policy: Arc::clone(&callback_interaction_port),
                            approval_bindings: callback_approval_bindings.clone(),
                            #[cfg(feature = "test-observation")]
                            frame_observation: Arc::clone(&callback_frame_observation),
                            #[cfg(any(test, feature = "test-support"))]
                            malformed_approval_observer: Arc::clone(&callback_malformed_approval_observer),
                            refusal_reasons: Arc::clone(&callback_permission_refusal_reasons),
                            endpoint_id: Arc::clone(&callback_endpoint_id),
                            persistence_target,
                            #[cfg(any(test, feature = "test-observation"))]
                            refusal_warnings: Arc::clone(&callback_approval_refusal_warnings),
                            #[cfg(any(test, feature = "test-observation"))]
                            permission_outcome: Arc::clone(&callback_permission_outcome),
                        };
                        if context.is_none() {
                            record_permission_refusal(
                                &dispatch_state,
                                request.session_id.0.as_ref(),
                                None,
                                ExternalProviderApprovalRefusalReason::MissingPromptContext,
                            )
                            .await;
                        }
                        spawn_external_approval_dispatch(
                            request,
                            responder,
                            connection,
                            context,
                            dispatch_state,
                        )
                    },
                    agent_client_protocol::on_receive_request!(),
                )
                .with_handler(ProviderAuthStatusHandler::new(
                    callback_auth_status,
                    auth_routes,
                    callback_event_sink,
                ))
                .with_handler(ProviderCursorQuestionHandler::new(
                    Arc::clone(&callbacks),
                    callback_question_bindings,
                    callback_question_port,
                ))
                .with_handler(ProviderCursorCreatePlanHandler::new(
                    Arc::clone(&callbacks),
                    Arc::clone(&todo_state),
                    Arc::clone(&task_event_sink),
                    callback_plan_bindings,
                    callback_plan_port,
                    task_shutdown.clone(),
                    sink_closed.clone(),
                ))
                .with_handler(ProviderFormElicitationHandler::new(
                    callback_elicitation_bindings,
                    callback_elicitation_port,
                ))
                .with_handler(ProviderCursorTodoHandler::new(
                    callbacks,
                    todo_state,
                    Arc::clone(&task_event_sink),
                    task_shutdown.clone(),
                    sink_closed.clone(),
                ))
                .with_handler(ProviderRequestFallback);
            #[cfg(feature = "test-observation")]
            let builder = {
                let fatal_callback_bindings = connection_approval_bindings.clone();
                builder.with_spawned(move |connection| async move {
                    fatal_callback_wire
                        .fatal_callback_requested_for_test()
                        .await;
                    let _registered = fatal_callback_bindings.spawn_callback(&connection, async {
                        Err(agent_client_protocol::Error::internal_error())
                    });
                    Ok(())
                })
            };
            let connection = builder.connect_with(
                Lines::new(outgoing, incoming),
                async move |connection| {
                    let initialized = tokio::select! {
                        biased;
                        () = task_shutdown.cancelled() => {
                            foreground_retirement.cancel();
                            return Ok(());
                        }
                        response = router_clock::timeout_at(
                            clock.as_ref(),
                            initialize_deadline,
                            initialize_provider_connection(
                                &connection,
                                model_picker,
                                connection_behavior.initialization_authentication(),
                            ),
                        ) => match response {
                            Ok(response) => response,
                            Err(_) => Err(ExternalProviderRuntimeError::InitializeTimeout),
                        },
                    };
                    let steer_wire = connection_behavior.steer_wire();
                    let admission = initialized.and_then(|response| {
                        super::provider_client_initialization::provider_protocol_admission(response, steer_wire)
                    });
                    let opened = match admission {
                        Ok((admission, capabilities)) => {
                            let injected_mcp = configured_mcp_servers.for_agent(admission.supports_mcp_http, connection_behavior.mcp_tool_schema_patterns());
                            let _already_set = injected_mcp_names.set(injected_mcp.names.clone());
                            let reasoning = super::provider_model_discovery::read_connection_models(
                                &connection, connection_behavior.as_ref(), clock.as_ref(), initialize_deadline, &task_shutdown,
                            ).await;
                            let configuration = crate::owner_session_open::OwnerOpenConfiguration {
                                behavior: connection_behavior,
                                mcp_servers: injected_mcp.servers,
                                capabilities: capabilities.clone(), reasoning,
                                auth_status: open_auth_status,
                                #[cfg(any(test, feature = "test-observation"))]
                                observed_tool_calls,
                                #[cfg(feature = "test-observation")]
                                reply_test_wire: Some(reply_test_wire),
                            };
                            let _writer_gone = start_writer.send((connection.clone(), configuration));
                            let _reader_gone = ready_tx.send(Ok((admission, capabilities)));
                            true
                        }
                        Err(error) => { let _reader_gone = ready_tx.send(Err(error)); false }
                    };
                    let _reader_gone = admission_settled_tx.send(());
                    if opened {
                        let mut listings = tokio::task::JoinSet::new();
                        loop {
                            tokio::select! {
                                () = task_shutdown.cancelled() => break,
                                command = command_rx.recv() => match command {
                                    Some(ProviderCommand { cwd, reply }) => {
                                        let connection = connection.clone();
                                        let stopped = task_shutdown.clone();
                                        listings.spawn(async move {
                                            let result = tokio::select! {
                                                () = stopped.cancelled() => Err(ExternalProviderRuntimeError::TransportFailure),
                                                listed = provider_lifecycle_requests::list_provider_sessions(connection, cwd) => listed,
                                            };
                                            let _reader_gone = reply.send(result);
                                        });
                                    }
                                    None => break,
                                },
                                Some(result) = listings.join_next(), if !listings.is_empty() => {
                                    if result.is_err() { listing_shutdown_failed.store(true, Ordering::Relaxed); }
                                }
                            }
                        }
                        task_shutdown.cancel();

                        while let Some(result) = listings.join_next().await {
                            if result.is_err() { listing_shutdown_failed.store(true, Ordering::Relaxed); }
                        }
                    }
                    foreground_retirement.cancel();
                    Ok(())
                },
            );
            let mut connection = Box::pin(connection);
            let (child_exited, sdk_failed) = tokio::select! {
                result = &mut connection => (false, result.is_err()),
                () = lifetime.exited() => {
                    connection_retirement.cancel();
                    // The exited child may have flushed its initialize response into stdout.
                    // Let the connection settle admission before retiring it.
                    tokio::select! {
                        _settled = admission_settled_rx => {}
                        _result = &mut connection => {}
                    }
                    (true, false)
                },
            };
            // The SDK may drop its foreground and its listing tasks. The
            // ordered writer is joined by this task after the SDK is gone.
            drop(connection);
            #[cfg(feature = "test-observation")]
            provider_exit_observation.after_sdk_drop_for_test().await;
            connection_approval_bindings.stop_connection();
            connection_retirement.cancel();
            #[cfg(feature = "test-observation")]
            provider_exit_observation.publish_provider_end_for_test({
                use crate::owner_wire::ProviderConnectionEnd;
                if child_exited {
                    ProviderConnectionEnd::ChildExited
                } else if sdk_failed {
                    ProviderConnectionEnd::SdkFailed
                } else {
                    ProviderConnectionEnd::SdkReturned
                }
            });
            #[cfg(not(feature = "test-observation"))]
            let _ = sdk_failed;
            #[cfg(feature = "test-observation")]
            let writer_result = provider_exit_observation
                .await_observed_writer_for_test(writer)
                .await;
            #[cfg(not(feature = "test-observation"))]
            let writer_result = writer.await;
            if writer_result.is_err() {
                task_shutdown_failed.store(true, Ordering::Relaxed);
            }

            #[cfg(feature = "test-observation")]
            provider_exit_observation.publish_provider_reap_start_for_test();
            if !child_exited {
                lifetime.end().await;
            }
            #[cfg(feature = "test-observation")]
            mark_connection_drain_started.cancel();
            connection_approval_bindings.drain_connection().await;
            #[cfg(feature = "test-observation")]
            mark_provider_reaping_finished.cancel();
            if let Some(stderr_task) = stderr_task {
                let _result = stderr_task.await;
            }
        });

        let (admission, base_capabilities) =
            match router_clock::timeout_at(client_clock.as_ref(), initialize_deadline, ready_rx)
                .await
            {
                Ok(Ok(Ok(admission))) => admission,
                Ok(Ok(Err(error))) => {
                    shutdown.cancel();
                    let _result = task.await;
                    return Err(error);
                }
                Ok(Err(_)) => {
                    shutdown.cancel();
                    let _result = task.await;
                    return Err(ExternalProviderRuntimeError::Initialize(
                        "provider connection closed before initialization".to_owned(),
                    ));
                }
                Err(_) => {
                    shutdown.cancel();
                    let _result = task.await;
                    return Err(ExternalProviderRuntimeError::InitializeTimeout);
                }
            };
        Ok(Self {
            admission,
            base_capabilities,
            auth_status,
            clock: client_clock,
            shutdown,
            sink_closed: client_sink_closed,
            retirement,
            task: tokio::sync::Mutex::new(Some(task)),
            #[cfg(feature = "test-observation")]
            connection_settled,
            #[cfg(feature = "test-observation")]
            connection_drain_started,
            #[cfg(feature = "test-observation")]
            provider_reaping_finished,
            shutdown_failed,
            frame_observation,
            commands: command_tx,
            owner_wire,
            provider_behavior,
            #[cfg(any(test, feature = "test-observation"))]
            permission_request_count,
            #[cfg(any(test, feature = "test-observation"))]
            permission_outcome,
            #[cfg(any(test, feature = "test-support"))]
            malformed_approval_observer,
            _event_sink: event_sink,
            approval_bindings,
            permission_refusal_reasons,
            endpoint_id,
            #[cfg(any(test, feature = "test-observation"))]
            approval_refusal_warnings,
            #[cfg(any(test, feature = "test-observation"))]
            test_tool_calls,
        })
    }
}
