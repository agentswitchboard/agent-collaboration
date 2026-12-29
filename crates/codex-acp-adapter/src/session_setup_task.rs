//! Native setup runs outside frontend routing; the registry publishes the returned binding.
use crate::{
    AcpSchemaCatalog, AcpSessionBinding, ConversationOperationRecorder, SessionSetupError,
    SessionSetupInputs,
};
use codex_native_integration::{NativePayloadSchemas, NativeProtocolConnection};
use collaboration_protocol::{CodexGeneration, OperationId, SessionId};
use serde_json::Value;
use std::{path::PathBuf, sync::Arc};

pub(crate) struct SetupTaskInputs {
    pub drain: Option<crate::orphan_drain::DrainContext>,
    pub known_session: Option<AcpSessionBinding>,
    pub backend_path: PathBuf,
    pub schemas: Arc<NativePayloadSchemas>,
    pub generation: CodexGeneration,
    pub params: Value,
    pub create_new: bool,
    pub operation_id: Option<OperationId>,
    pub recorder: Arc<dyn ConversationOperationRecorder>,
    pub cancellation_barrier: Option<crate::CancellationBarrier>,
    pub scratch_scopes: Arc<dyn crate::ScratchScopeRegister>,
    pub generation_retirement: tokio_util::sync::CancellationToken,
    pub session_presence: Option<crate::CodexSessionPresence>,
    pub managed_access: Option<Arc<dyn crate::CodexSessionAccess>>,
}
/// Codex does not remember a thread's servers, so a load gives them again.
async fn thread_servers(
    access: Option<Arc<dyn crate::CodexSessionAccess>>,
    session: Option<String>,
) -> Result<Option<crate::RouterThreadServers>, SessionSetupError> {
    match (access, session) {
        (Some(access), Some(session)) => access.thread_servers(&session).await.map_err(|error| {
            tracing::warn!(session, %error, "a session was not loaded: it cannot have its tools");
            SessionSetupError::ToolServersUnavailable {
                reason: error.to_string(),
            }
        }),
        _ => Ok(None),
    }
}
pub(crate) type SetupOutcome = Result<(Vec<Value>, Value), SessionSetupError>;

pub(crate) struct SetupTaskOutput {
    pub binding: Option<AcpSessionBinding>,
    pub outcome: SetupOutcome,
}

pub(crate) async fn run_held_adoption(
    binding: &AcpSessionBinding,
    generation: &CodexGeneration,
    params: &Value,
) -> SetupOutcome {
    let mut catalog = AcpSchemaCatalog::load().map_err(|_| SessionSetupError::SchemaUnavailable)?;
    binding
        .adopt_unmaterialized(&mut catalog, generation, params)
        .await?;
    Ok((Vec::new(), binding.setup_result()))
}
pub(crate) async fn run_session_setup(inputs: SetupTaskInputs) -> SetupTaskOutput {
    let mut catalog = match AcpSchemaCatalog::load() {
        Ok(catalog) => catalog,
        Err(_) => {
            return SetupTaskOutput {
                binding: inputs.known_session,
                outcome: Err(SessionSetupError::SchemaUnavailable),
            };
        }
    };
    let tool_servers = if inputs.create_new {
        Ok(None)
    } else {
        let session = inputs.params.get("sessionId").and_then(Value::as_str);
        thread_servers(inputs.managed_access.clone(), session.map(str::to_owned)).await
    };
    if let Some(mut session) = inputs.known_session {
        let tool_servers = match tool_servers {
            Ok(servers) => servers,
            // Nothing was sent, so the session stays as it is.
            Err(error) => {
                return SetupTaskOutput {
                    binding: Some(session),
                    outcome: Err(error),
                };
            }
        };
        session.restore_grant(tool_servers.as_ref(), &inputs.scratch_scopes);
        let outcome = match session
            .resume_with_receipt(
                &mut catalog,
                &inputs.generation,
                &inputs.params,
                tool_servers.as_ref(),
            )
            .await
        {
            Ok(response)
                if crate::session_creation::native_thread_activity(&response)
                    == crate::session_creation::NativeThreadActivity::Active =>
            {
                if let Some(drain) = &inputs.drain {
                    drain.on_busy(session, &response);
                }
                return SetupTaskOutput {
                    binding: None,
                    outcome: Err(SessionSetupError::Busy),
                };
            }
            Ok(response)
                if crate::session_creation::native_thread_activity(&response)
                    == crate::session_creation::NativeThreadActivity::Invalid =>
            {
                Err(SessionSetupError::NativeThreadStatusUnavailable)
            }
            Ok(response)
                if inputs
                    .cancellation_barrier
                    .as_ref()
                    .is_some_and(|barrier| !barrier.resolved_by_resume(&response)) =>
            {
                Err(SessionSetupError::CancellationUnresolved)
            }
            Ok(response) => {
                let history = if crate::history_projection::history_replay_requested(&inputs.params)
                {
                    crate::project_history(&mut catalog, session.session_id(), &response)
                } else {
                    Ok(Vec::new())
                };
                history
                    .map(|history| (history, session.setup_result()))
                    .map_err(|_| SessionSetupError::OutcomeUnknown)
            }
            Err(error) => Err(error),
        };
        let detached = matches!(
            &outcome,
            Err(SessionSetupError::Busy
                | SessionSetupError::NativeThreadStatusUnavailable
                | SessionSetupError::OutcomeUnknown
                | SessionSetupError::Unavailable)
        );
        return SetupTaskOutput {
            binding: if detached { None } else { Some(session) },
            outcome,
        };
    }
    let operation_id = inputs.operation_id.clone();
    if inputs.create_new {
        let Some(operation_id) = operation_id.as_ref() else {
            return SetupTaskOutput {
                binding: None,
                outcome: Err(SessionSetupError::InvalidParameters),
            };
        };
        if inputs
            .recorder
            .admit_create(operation_id, &inputs.generation)
            .await
            .is_err()
        {
            return SetupTaskOutput {
                binding: None,
                outcome: Err(SessionSetupError::Unavailable),
            };
        }
    }
    let outcome = async {
        let tool_servers = tool_servers?;
        let connection = NativeProtocolConnection::connect(&inputs.backend_path)
            .await
            .map_err(|_| SessionSetupError::Unavailable)?;
        let setup = SessionSetupInputs {
            actor_policy: crate::CreateActorPolicy::LocalSessions,
            connection,
            schemas: inputs.schemas,
            generation: inputs.generation,
            params: inputs.params,
            operation_id: operation_id.clone(),
            recorder: Arc::clone(&inputs.recorder),
            scratch_scopes: inputs.scratch_scopes,
        };
        if inputs.create_new {
            let mut session = AcpSessionBinding::create(&mut catalog, setup).await?;
            let session_id = SessionId::try_from(session.session_id().to_owned())
                .map_err(|_| SessionSetupError::OutcomeUnknown)?;
            session.admit(
                session_id.clone(),
                inputs.generation_retirement,
                inputs.session_presence.as_ref(),
            );
            if let Some(operation_id) = operation_id.as_ref() {
                // The created binding reports its native permission mode.
                let permission_mode = session
                    .permission_mode_report()
                    .ok_or(SessionSetupError::OutcomeUnknown)?;
                inputs
                    .recorder
                    .record_created(operation_id, &session_id, &permission_mode)
                    .await
                    .map_err(|_| SessionSetupError::OutcomeUnknown)?;
            }
            let result = session.new_session_result();
            Ok((session, Vec::new(), result))
        } else {
            let (mut session, history) = AcpSessionBinding::load_existing_guarded(
                &mut catalog,
                setup,
                inputs.cancellation_barrier.as_ref(),
                tool_servers.as_ref(),
                inputs.drain.as_ref(),
            )
            .await?;
            let session_id = SessionId::try_from(session.session_id().to_owned())
                .map_err(|_| SessionSetupError::OutcomeUnknown)?;
            session.admit(
                session_id,
                inputs.generation_retirement,
                inputs.session_presence.as_ref(),
            );
            let result = session.setup_result();
            Ok((session, history, result))
        }
    }
    .await;
    match outcome {
        Ok((session, history, result)) => SetupTaskOutput {
            binding: Some(session),
            outcome: Ok((history, result)),
        },
        Err(error) => {
            let known_not_submitted = matches!(
                error,
                SessionSetupError::InvalidParameters
                    | SessionSetupError::ConfigurationMismatch
                    | SessionSetupError::ModelMismatch { .. }
                    | SessionSetupError::AccessMismatch { .. }
                    | SessionSetupError::NativeRejected
                    | SessionSetupError::SchemaUnavailable
                    | SessionSetupError::ToolServersUnavailable { .. }
                    | SessionSetupError::HostLocationsUnavailable { .. }
            );
            let error = if let Some(operation_id) = operation_id.as_ref() {
                if inputs
                    .recorder
                    .record_failure(operation_id, known_not_submitted)
                    .await
                    .is_err()
                {
                    SessionSetupError::OutcomeUnknown
                } else {
                    error
                }
            } else {
                error
            };
            SetupTaskOutput {
                binding: None,
                outcome: Err(error),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{SetupTaskInputs, run_held_adoption, run_session_setup};

    /// These setup cases don't observe scratch scopes.
    struct IgnoredScratchScopes;
    impl crate::ScratchScopeRegister for IgnoredScratchScopes {
        fn opened(&self, _: &std::path::Path) {}
        fn closed(&self, _: &std::path::Path) {}
    }
    use crate::{
        AcpSchemaCatalog, AcpSessionBinding, ConversationOperationRecorder,
        ConversationRecordFuture, SessionSetupInputs,
    };
    use codex_native_integration::{
        NativePayloadSchemas, NativeProtocolConnection, NativeSchemaBundle,
    };
    use collaboration_protocol::{CodexGeneration, OperationId, SessionId};
    use futures_util::{SinkExt, StreamExt};
    use serde_json::{Value, json};
    use std::{collections::BTreeMap, path::PathBuf, sync::Arc};
    use tokio_tungstenite::{
        WebSocketStream,
        tungstenite::{Message, protocol::Role},
    };

    struct AcceptingRecorder;

    impl ConversationOperationRecorder for AcceptingRecorder {
        fn admit_create<'a>(
            &'a self,
            _operation_id: &'a OperationId,
            _generation: &'a CodexGeneration,
        ) -> ConversationRecordFuture<'a> {
            Box::pin(async { Ok(()) })
        }

        fn before_native_dispatch<'a>(
            &'a self,
            _operation_id: &'a OperationId,
        ) -> ConversationRecordFuture<'a> {
            Box::pin(async { Ok(()) })
        }

        fn record_created<'a>(
            &'a self,
            _operation_id: &'a OperationId,
            _session_id: &'a SessionId,
            _permission_mode: &'a collaboration_protocol::CodexPermissionModeReport,
        ) -> ConversationRecordFuture<'a> {
            Box::pin(async { Ok(()) })
        }

        fn record_failure<'a>(
            &'a self,
            _operation_id: &'a OperationId,
            _known_not_submitted: bool,
        ) -> ConversationRecordFuture<'a> {
            Box::pin(async { Ok(()) })
        }
    }

    fn native_schemas() -> Arc<NativePayloadSchemas> {
        let definitions: serde_json::Map<String, Value> = [
            "ThreadFork",
            "ThreadLoadedList",
            "ThreadRead",
            "ThreadResume",
            "ThreadStart",
            "TurnInterrupt",
            "TurnStart",
            "TurnSteer",
        ]
        .into_iter()
        .flat_map(|name| {
            [
                (format!("{name}Params"), json!({"type":"object"})),
                (format!("{name}Response"), json!({"type":"object"})),
            ]
        })
        .collect();
        let bundle = NativeSchemaBundle::from_documents(BTreeMap::from([(
            "codex_app_server_protocol.schemas.json".to_owned(),
            serde_json::to_vec(&json!({"definitions":{"v2":definitions}}))
                .unwrap_or_else(|error| panic!("JSON: {error}")),
        )]))
        .unwrap_or_else(|error| panic!("bundle: {error}"));
        Arc::new(
            NativePayloadSchemas::from_bundle(&bundle)
                .unwrap_or_else(|error| panic!("schemas: {error}")),
        )
    }

    #[tokio::test]
    async fn existing_binding_load_reports_permissions_and_skips_history_replay_capacity() {
        let schemas = native_schemas();
        let generation: CodexGeneration = serde_json::from_value(
            json!({"serviceEpoch":"00000000-0000-4000-8000-000000000001","generation":1}),
        )
        .unwrap_or_else(|error| panic!("generation: {error}"));
        let (client, server) = tokio::net::UnixStream::pair().unwrap();
        let connection = NativeProtocolConnection::from_websocket(
            WebSocketStream::from_raw_socket(client, Role::Client, None).await,
        );
        let long_items = (0..1025)
            .map(|index| {
                json!({"type":"agentMessage","id":format!("message-{index}"),"text":"old reply"})
            })
            .collect::<Vec<_>>();
        let fixture = tokio::spawn(async move {
            let mut server = WebSocketStream::from_raw_socket(server, Role::Server, None).await;
            for items in [Vec::new(), long_items] {
                let frame = server.next().await.unwrap().unwrap();
                let request: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
                assert_eq!(request["method"], "thread/resume");
                assert_eq!(request["params"]["threadId"], "thread-a");
                server
                    .send(Message::Text(
                        json!({
                            "id":request["id"],
                            "result":{"cwd":"/work","thread":{"id":"thread-a","cwd":"/work","status":{"type":"idle"},"turns":[{"id":"turn-a","status":"completed","items":items}]}}
                        })
                        .to_string()
                        .into(),
                    ))
                    .await
                    .unwrap();
            }
        });

        let mut catalog =
            AcpSchemaCatalog::load().unwrap_or_else(|error| panic!("catalog: {error}"));
        let params = json!({
            "sessionId":"thread-a",
            "cwd":"/work",
            "mcpServers":[],
            "_meta":{"codex-router/replayHistory":false}
        });
        let (mut binding, initial_history) = AcpSessionBinding::load_existing(
            &mut catalog,
            SessionSetupInputs {
                actor_policy: crate::CreateActorPolicy::LocalSessions,
                scratch_scopes: Arc::new(IgnoredScratchScopes),
                operation_id: None,
                recorder: Arc::new(AcceptingRecorder),
                connection,
                schemas: Arc::clone(&schemas),
                generation: generation.clone(),
                params: params.clone(),
            },
        )
        .await
        .unwrap_or_else(|error| panic!("initial load: {error}"));
        assert!(initial_history.is_empty());
        binding.created_profile = Some(crate::session_creation::CreatedSessionProfile {
            access: collaboration_protocol::RouterAccess::WorkspaceWrite,
            scratch_lease: crate::ScratchScopeLease::open(
                &(Arc::new(IgnoredScratchScopes) as Arc<dyn crate::ScratchScopeRegister>),
                std::path::Path::new("/recorded-scratch"),
            ),
        });

        let resumed = run_session_setup(SetupTaskInputs {
            drain: None,
            scratch_scopes: Arc::new(IgnoredScratchScopes),
            generation_retirement: tokio_util::sync::CancellationToken::new(),
            session_presence: None,
            managed_access: None,
            known_session: Some(binding),
            backend_path: PathBuf::new(),
            schemas: Arc::clone(&schemas),
            generation: generation.clone(),
            params: params.clone(),
            create_new: false,
            operation_id: None,
            recorder: Arc::new(AcceptingRecorder),
            cancellation_barrier: None,
        })
        .await;
        let (_history, result) = resumed
            .outcome
            .unwrap_or_else(|error| panic!("existing-binding resume: {error}"));
        let expected = json!(["profile", "sandbox", "writableRoots", "network"]);
        assert_eq!(
            result["_meta"]["codexRouter"]["permissionDifferences"],
            expected
        );
        let mut binding = resumed.binding.unwrap();
        binding.materialized = false;
        let (_, result) = run_held_adoption(&binding, &generation, &params)
            .await
            .unwrap();
        assert_eq!(
            result["_meta"]["codexRouter"]["permissionDifferences"],
            expected
        );
        fixture.await.unwrap();
    }
}
