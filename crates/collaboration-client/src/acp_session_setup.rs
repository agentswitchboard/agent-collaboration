//! ACP session selection and its setup evidence.
use super::{
    AcpConversation, ClientError, ConversationCreateRequest, ConversationCreateResult,
    ConversationEvent, SessionRef, SetupUpdateDelivery, Value, json, prepare_project_write_areas,
    prepare_session_scratch, router_metadata_effort, session_scratch_scope,
    validate_conversation_create_request, validate_conversation_endpoint,
};

impl AcpConversation {
    /// Connects, initializes, and selects exactly one existing or newly-created
    /// Codex conversation. The returned client remains attached for a following
    /// prompt; dropping it never deletes the backend conversation.
    pub async fn create(
        access: &crate::CollaborationAccess,
        request: ConversationCreateRequest,
        emit: &mut impl FnMut(ConversationEvent) -> Result<(), ClientError>,
    ) -> Result<(Self, ConversationCreateResult), crate::OperationError> {
        validate_conversation_create_request(&request)
            .map_err(|source| crate::OperationError::before_dispatch("validation", None, source))?;
        let endpoint_id = request.endpoint.endpoint_id.clone();
        let mut client = Self::connect_with_context(access, endpoint_id).await?;
        validate_conversation_endpoint(&client.endpoint, &request.endpoint)
            .map_err(|source| crate::OperationError::before_dispatch("validation", None, source))?;
        let target = client
            .open_session_with_context(&request, emit, SetupUpdateDelivery::StreamToCaller)
            .await?;
        let permission_differences = client.permission_differences.clone();
        Ok((
            client,
            ConversationCreateResult {
                target,
                permission_differences,
            },
        ))
    }
    pub async fn open_session(
        &mut self,
        request: &ConversationCreateRequest,
        emit: &mut impl FnMut(ConversationEvent) -> Result<(), ClientError>,
    ) -> Result<SessionRef, ClientError> {
        self.open_session_with_context(request, emit, SetupUpdateDelivery::StreamToCaller)
            .await
            .map_err(crate::OperationError::into_source)
    }

    pub(crate) async fn open_session_with_context(
        &mut self,
        request: &ConversationCreateRequest,
        emit: &mut impl FnMut(ConversationEvent) -> Result<(), ClientError>,
        setup_updates: SetupUpdateDelivery,
    ) -> Result<SessionRef, crate::OperationError> {
        validate_conversation_create_request(request)
            .map_err(|source| crate::OperationError::before_dispatch("validation", None, source))?;
        // A requested switch retires the previous selection even when setup rejects
        // or its future is cancelled. Only completed setup may enable a prompt.
        self.session_ready = false;
        self.target = None;
        self.pending_updates.clear();
        self.pending_bytes = 0;
        self.permission_differences.clear();
        self.permission_mode = None;
        if !request.cwd.is_absolute() {
            return Err(crate::OperationError::before_dispatch(
                "validation",
                None,
                ClientError::Protocol("ACP cwd must be absolute"),
            ));
        }
        let target = if let Some(id) = &request.session {
            let target = SessionRef {
                endpoint: self.endpoint.clone(),
                session_id: id.clone(),
            };
            if !self.load_supported {
                return Err(crate::OperationError::before_dispatch(
                    "load",
                    Some(target),
                    ClientError::UnsupportedCapability("ACP session/load"),
                ));
            }
            self.target = Some(target.clone());
            let mut metadata = serde_json::Map::new();
            metadata.insert(
                "codexRouter".to_owned(),
                router_metadata_effort(request.effort.as_deref()),
            );
            metadata.insert("router".to_owned(), json!({"sessionRef":target}));
            if setup_updates == SetupUpdateDelivery::Discard {
                metadata.insert("codex-router/replayHistory".to_owned(), json!(false));
            }
            let params = json!({"sessionId":id,"cwd":request.cwd,"mcpServers":[],"_meta":metadata});
            self.validate("LoadSessionRequest", &params)
                .map_err(|source| {
                    crate::OperationError::before_dispatch("load", Some(target.clone()), source)
                })?;
            let result = self
                .request(
                    "session/load",
                    params,
                    Some(id),
                    setup_updates,
                    "LoadSessionRequest",
                    "LoadSessionResponse",
                )
                .await
                .map_err(|source| {
                    crate::OperationError::after_dispatch(
                        "load",
                        Some(target.clone()),
                        None,
                        source,
                    )
                })?;
            self.permission_differences = permission_differences(&result).map_err(|source| {
                crate::OperationError::after_dispatch("load", Some(target.clone()), None, source)
            })?;
            target
        } else {
            let params = codex_session_new_params(&self.service_directory, request)?;
            prepare_codex_session_new(&params).await?;
            let stage = if request.fork.is_some() {
                "fork"
            } else {
                "new"
            };
            self.validate("NewSessionRequest", &params)
                .map_err(|source| crate::OperationError::before_dispatch(stage, None, source))?;
            let result = self
                .request(
                    "session/new",
                    params,
                    None,
                    setup_updates,
                    "NewSessionRequest",
                    "NewSessionResponse",
                )
                .await
                .map_err(|source| {
                    crate::OperationError::after_dispatch(stage, None, None, source)
                })?;
            self.permission_differences = permission_differences(&result).map_err(|source| {
                crate::OperationError::after_dispatch(stage, None, None, source)
            })?;
            self.permission_mode = permission_mode(&result).map_err(|source| {
                crate::OperationError::after_dispatch(stage, None, None, source)
            })?;
            SessionRef {
                endpoint: self.endpoint.clone(),
                session_id: result
                    .get("sessionId")
                    .and_then(Value::as_str)
                    .ok_or(ClientError::Protocol("ACP session ID missing"))
                    .map_err(|source| {
                        crate::OperationError::after_dispatch(stage, None, None, source)
                    })?
                    .to_owned()
                    .try_into()
                    .map_err(|_| {
                        crate::OperationError::after_dispatch(
                            stage,
                            None,
                            None,
                            ClientError::Protocol("invalid session ID"),
                        )
                    })?,
            }
        };
        self.target = Some(target.clone());
        emit(ConversationEvent::SessionReady(target.clone())).map_err(|source| {
            crate::OperationError::after_dispatch("setup", Some(target.clone()), None, source)
        })?;
        for update in std::mem::take(&mut self.pending_updates) {
            emit(ConversationEvent::SessionUpdate {
                target: target.clone(),
                update,
            })
            .map_err(|source| {
                crate::OperationError::after_dispatch("setup", Some(target.clone()), None, source)
            })?;
        }
        self.pending_bytes = 0;
        self.session_ready = true;
        Ok(target)
    }
}

/// Builds session/new parameters for a fresh thread or a fork.
pub fn codex_session_new_params(
    service_directory: &std::path::Path,
    request: &ConversationCreateRequest,
) -> Result<Value, crate::OperationError> {
    validate_conversation_create_request(request)
        .map_err(|source| crate::OperationError::before_dispatch("validation", None, source))?;
    if request.session.is_some() {
        return Err(crate::OperationError::before_dispatch(
            "validation",
            None,
            ClientError::InvalidRequest("session/new requires a fresh thread or fork"),
        ));
    }
    // On fork, the adapter fills omitted model and effort from the source thread.
    let mut metadata = serde_json::Map::new();
    if let Some(model) = &request.model {
        metadata.insert("model".to_owned(), json!(model));
    }
    if let Some(effort) = &request.effort {
        metadata.insert("effort".to_owned(), json!(effort));
    }
    let scratch_scope = request
        .root_message_id
        .as_ref()
        .map(|value| String::from(value.clone()))
        .unwrap_or_else(session_scratch_scope);
    let scratch_path = codex_scratch_path(service_directory, &scratch_scope)?;
    metadata.extend([
        ("access".into(), json!(request.access)),
        ("createdBy".into(), json!(request.created_by)),
        ("approver".into(), json!(request.approver)),
        ("rootMessageId".into(), json!(request.root_message_id)),
        ("scratchScope".into(), json!(scratch_scope)),
        ("scratchPath".into(), json!(scratch_path)),
        ("operationId".into(), json!(request.operation_id)),
    ]);
    if let Some(source_thread_id) = &request.fork {
        metadata.insert("forkThreadId".into(), json!(source_thread_id));
    }
    if let Some(mode) = &request.mode {
        metadata.insert("mode".into(), json!(mode));
    }
    Ok(json!({"cwd":request.cwd,"mcpServers":[],"_meta":{"codexRouter":metadata}}))
}

fn codex_scratch_path(
    service_directory: &std::path::Path,
    scratch_scope: &str,
) -> Result<std::path::PathBuf, crate::OperationError> {
    Ok(service_directory
        .parent()
        .ok_or(ClientError::Protocol("service directory has no owner root"))
        .map_err(|source| crate::OperationError::before_dispatch("preparation", None, source))?
        .join("scratch")
        .join(scratch_scope))
}

/// Build native parameters from a validated remote start on the executing Mac.
pub fn codex_remote_session_new_params(
    service_directory: &std::path::Path,
    request: &collaboration_protocol::ConversationCreateRequest,
) -> Result<Value, crate::OperationError> {
    use collaboration_protocol::RouterAccess;
    let scope = session_scratch_scope();
    let path = codex_scratch_path(service_directory, &scope)?;
    let access = match request.requested_policy.access {
        RouterAccess::WriteRestricted => "write-restricted",
        RouterAccess::WorkspaceWrite => "workspace-write",
    };
    let settings = request.settings.as_ref();
    Ok(json!({
        "cwd":request.working_directory,"mcpServers":[],
        "_meta":{"codexRouter":{
            "createdBy":request.created_by,"approver":request.approver,
            "model":settings.and_then(|s|s.model.as_deref()),
            "effort":settings.and_then(|s|s.effort.as_deref()),
            "mode":"auto","access":access,
            "scratchScope":scope,"scratchPath":path,"operationId":request.operation_id,
        }}
    }))
}

/// Prepares directories from parameters assembled by `codex_session_new_params`.
/// The in-process launch port calls this after admission authorizes the create.
pub async fn prepare_codex_session_new(params: &Value) -> Result<(), crate::OperationError> {
    let preparation_error =
        |source| crate::OperationError::before_dispatch("preparation", None, source);
    let cwd = params
        .get("cwd")
        .and_then(Value::as_str)
        .map(std::path::Path::new)
        .ok_or(ClientError::Protocol("ACP cwd missing"))
        .map_err(preparation_error)?;
    let scratch = params
        .pointer("/_meta/codexRouter/scratchPath")
        .and_then(Value::as_str)
        .map(std::path::Path::new)
        .ok_or(ClientError::Protocol("ACP scratch path missing"))
        .map_err(preparation_error)?;
    let access = params
        .pointer("/_meta/codexRouter/access")
        .and_then(Value::as_str);
    prepare_project_write_areas(cwd, access)
        .map_err(ClientError::from)
        .map_err(preparation_error)?;
    prepare_session_scratch(scratch)
        .await
        .map_err(preparation_error)
}

fn permission_mode(
    result: &Value,
) -> Result<Option<collaboration_protocol::CodexPermissionModeReport>, ClientError> {
    result
        .pointer("/_meta/codexRouter/permissionMode")
        .map(|mode| {
            serde_json::from_value(mode.clone())
                .map_err(|_| ClientError::Protocol("invalid permission mode"))
        })
        .transpose()
}

fn permission_differences(
    result: &Value,
) -> Result<Vec<collaboration_protocol::PermissionDifference>, ClientError> {
    result
        .pointer("/_meta/codexRouter/permissionDifferences")
        .map_or_else(
            || Ok(Vec::new()),
            |differences| {
                serde_json::from_value(differences.clone())
                    .map_err(|_| ClientError::Protocol("invalid permission differences"))
            },
        )
}

#[cfg(test)]
mod tests {
    use super::permission_differences;
    use collaboration_protocol::PermissionDifference;
    use serde_json::json;

    #[test]
    fn setup_reports_parse_closed_classes_and_accept_old_responses() {
        assert_eq!(permission_differences(&json!({})).unwrap(), vec![]);
        assert_eq!(
            permission_differences(
                &json!({"_meta":{"codexRouter":{"permissionDifferences":["writableRoots"]}}})
            )
            .unwrap(),
            vec![PermissionDifference::WritableRoots]
        );
        for invalid in [
            json!(["/private/path"]),
            json!(["unknown"]),
            json!("writableRoots"),
            json!(null),
        ] {
            assert!(
                permission_differences(
                    &json!({"_meta":{"codexRouter":{"permissionDifferences":invalid}}})
                )
                .is_err()
            );
        }
    }
}
