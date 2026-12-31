//! Session-start admission and reuse policy for managed provider creations.
//!
//! Keeps caller validation, Central admission gating, and `CentralGrant`
//! duplicate-operation policy out of the Host composition layer (`REVIEW.md` `R004`).

use collaboration_protocol::{
    ConversationCreateRequest, ConversationOperationFailure, ConversationOperationFailureKind,
    ConversationOperationFailureStage, NonEmptyText, OperationId, ProviderOperationEffect,
    SessionRef, WorkspaceId,
};
use switchboard_message_system::{CentralWorkNextMove, CentralWorkRefusalStatus};

use crate::{AdmittedProviderStart, PreparedRegistration, ProviderSessionRegistration};

pub(crate) fn validation_failure(
    kind: ConversationOperationFailureKind,
    message: &str,
    operation_id: OperationId,
) -> ConversationOperationFailure {
    #[expect(
        clippy::expect_used,
        reason = "static non-empty ASCII fallback literal always satisfies NonEmptyText"
    )]
    let message = NonEmptyText::try_from(message.to_owned())
        .or_else(|_| NonEmptyText::try_from("provider session creation refused".to_owned()))
        .expect("static fallback message is non-empty");
    ConversationOperationFailure {
        kind,
        stage: ConversationOperationFailureStage::Validation,
        effect: ProviderOperationEffect::None,
        message,
        operation_id: Some(operation_id),
        invalid_setting: None,
        provider_code: None,
        target: None,
        endpoint: None,
        availability: None,
    }
}

/// Unconditionally refuses an unauthenticated `ProviderConversationBackend::create` call.
///
/// Never permits unregistered managed creation when Central start admission is absent.
#[must_use]
pub fn check_unproven_create_refusal(
    operation_id: OperationId,
    registrar: Option<&ProviderSessionRegistration>,
) -> ConversationOperationFailure {
    let Some(central) = registrar else {
        return validation_failure(
            ConversationOperationFailureKind::AuthenticationRequired,
            "managed provider conversation creation requires Hop 1 MCP session authentication",
            operation_id,
        );
    };
    let (kind, message) = match central.registered_link() {
        Err(refusal) if refusal.valid_move() == CentralWorkNextMove::EnrollThisMac => (
            ConversationOperationFailureKind::Unavailable,
            "enroll this Mac before starting a session",
        ),
        Err(refusal) if refusal.status == CentralWorkRefusalStatus::EnrollmentEnded => (
            ConversationOperationFailureKind::Unavailable,
            "this Mac's enrollment ended; enroll again before starting a session",
        ),
        Err(_) => (
            ConversationOperationFailureKind::Unavailable,
            "Central's enrolled link is not ready; try again when it is connected",
        ),
        Ok(_) => (
            ConversationOperationFailureKind::AuthenticationRequired,
            "this start has no Central authorization for the exact caller and request",
        ),
    };
    validation_failure(kind, message, operation_id)
}

/// Validates and admits an authenticated live parent session's managed provider create.
///
/// Never falls back to unregistered creation when Central admission is absent or offline.
#[expect(
    clippy::result_large_err,
    reason = "ConversationOperationFailure is the collaboration-protocol wire error type."
)]
pub fn admit_authenticated_session_create(
    registrar: Option<&ProviderSessionRegistration>,
    request: ConversationCreateRequest,
    creator_session: &SessionRef,
    workspace: Option<WorkspaceId>,
    is_full_access: bool,
    full_access_refusal: &str,
) -> Result<AdmittedProviderStart, ConversationOperationFailure> {
    if request.created_by.session() != Some(creator_session) {
        return Err(validation_failure(
            ConversationOperationFailureKind::AuthenticationRequired,
            "createdBy does not match the authenticated Hop 1 MCP session",
            request.operation_id,
        ));
    }
    if is_full_access {
        return Err(validation_failure(
            ConversationOperationFailureKind::AuthenticationRequired,
            full_access_refusal,
            request.operation_id,
        ));
    }
    let Some(central) = registrar else {
        return Err(validation_failure(
            ConversationOperationFailureKind::Unavailable,
            "Central session start admission is not configured on this Host",
            request.operation_id,
        ));
    };
    if let Err(refusal) = central.registered_link() {
        let message = if refusal.valid_move() == CentralWorkNextMove::EnrollThisMac {
            "enroll this Mac before starting a session"
        } else if refusal.status == CentralWorkRefusalStatus::EnrollmentEnded {
            "this Mac's enrollment ended; enroll again before starting a session"
        } else {
            "Central's enrolled link is not ready; try again when it is connected"
        };
        return Err(validation_failure(
            ConversationOperationFailureKind::Unavailable,
            message,
            request.operation_id,
        ));
    }
    let operation_id = request.operation_id.clone();
    central
        .admit_session_start(request, creator_session.clone(), workspace)
        .map_err(|error| {
            validation_failure(
                ConversationOperationFailureKind::AuthenticationRequired,
                error.message(),
                operation_id,
            )
        })
}

/// Refuses operation-ID reuse when creating under a single-use Central grant.
#[expect(
    clippy::result_large_err,
    reason = "ConversationOperationFailure is the collaboration-protocol wire error type."
)]
pub fn refuse_existing_operation_if_central_grant(
    operation_id: OperationId,
    registration: Option<&PreparedRegistration>,
) -> Result<(), ConversationOperationFailure> {
    if registration.is_some_and(PreparedRegistration::is_central_grant) {
        return Err(validation_failure(
            ConversationOperationFailureKind::InvalidRequest,
            "remote create operationId was already used; a CentralGrant create requires a fresh operationId",
            operation_id,
        ));
    }
    Ok(())
}

#[cfg(test)]
#[path = "create_admission_policy_test.rs"]
mod create_admission_policy_tests;

/// Validate the model, effort and auto mode required by the managed Codex adapter.
pub fn check_remote_codex_settings(
    request: &collaboration_protocol::ConversationCreateRequest,
) -> Result<(), &'static str> {
    let Some(settings) = &request.settings else {
        return Err("Codex needs both model and effort");
    };
    if settings.mode.as_deref().is_some_and(|mode| mode != "auto") {
        return Err("Codex accepts only auto mode");
    }
    if settings.fast.is_some() || !request.work_roots.is_empty() {
        return Err("Codex remote starts do not accept fast or work roots");
    }
    if [settings.model.as_deref(), settings.effort.as_deref()]
        .into_iter()
        .any(|value| {
            value.is_none_or(|text| text.is_empty() || text.chars().any(char::is_whitespace))
        })
    {
        return Err("Codex needs both model and effort without whitespace");
    }
    Ok(())
}

pub(crate) fn check_target_codex_settings(
    creator: &central_link_protocol::session_create_rpc::RemoteCreateCreator,
    request: &ConversationCreateRequest,
) -> Result<(), &'static str> {
    use central_link_protocol::session_create_rpc::RemoteCreateCreator;
    if !matches!(creator, RemoteCreateCreator::Person { .. }) {
        return check_remote_codex_settings(request);
    }
    let settings = request.settings.as_ref();
    if !matches!(
        settings.and_then(|s| s.mode.as_deref()),
        None | Some("auto" | "default" | "plan")
    ) {
        return Err("Codex accepts only auto, default or plan mode");
    }
    if !request.work_roots.is_empty() || settings.is_some_and(|s| s.fast.is_some()) {
        return Err("Codex remote starts do not accept fast or work roots");
    }
    if let Some(settings) = settings
        && [settings.model.as_deref(), settings.effort.as_deref()]
            .into_iter()
            .flatten()
            .any(|text| text.is_empty() || text.chars().any(char::is_whitespace))
    {
        return Err("Codex model and effort must be non-empty and contain no whitespace");
    }
    Ok(())
}
