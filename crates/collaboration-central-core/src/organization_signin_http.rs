//! HTTP policy shared by both hosts' private sign-in links.
use crate::{
    identity_contract::{AUTHORIZATION_REVISIONS_ROUTE, AuthorizationRevision},
    organization_signin_port::OrganizationSignInPort,
};
use axum::{
    Json, Router,
    extract::{State, rejection::JsonRejection},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::post,
};
use fleet_contracts::AuthorizationRevisionFailure;
use fleet_contracts::{
    ORGANIZATION_STATEMENT_DIGEST_ROUTE, PROVISION_ORGANIZATION_ROUTE, ProvisionOrganization,
    ReadOrganizationStatementDigest,
};
use serde::Serialize;
use std::sync::Arc;

/// Mount verified organization setup and reads only on the private link.
pub fn organization_signin_router<Port: OrganizationSignInPort>(port: Arc<Port>) -> Router {
    Router::new()
        .route(PROVISION_ORGANIZATION_ROUTE, post(provision::<Port>))
        .route(
            ORGANIZATION_STATEMENT_DIGEST_ROUTE,
            post(statement_digest::<Port>),
        )
        .route(
            AUTHORIZATION_REVISIONS_ROUTE,
            post(authorization_revision::<Port>),
        )
        .route(
            "/internal/device-login-decisions",
            post(device_login::<Port>),
        )
        .route(
            "/internal/machine-token-decisions",
            post(machine_token::<Port>),
        )
        .with_state(port)
}

async fn device_login<Port: OrganizationSignInPort>(
    State(port): State<Arc<Port>>,
    request: Result<Json<fleet_contracts::DecideDeviceLogin>, JsonRejection>,
) -> Response {
    let Ok(Json(request)) = request else {
        return wrong_operation();
    };
    let result = port.device_login(&request).await;
    let response = match result.answer {
        Ok(answer) => (StatusCode::OK, Json(answer)).into_response(),
        Err(_) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    };
    attach_after_reply(response, &request.organization_id, result.after_reply)
}
async fn machine_token<Port: OrganizationSignInPort>(
    State(port): State<Arc<Port>>,
    request: Result<Json<fleet_contracts::DecideMachineToken>, JsonRejection>,
) -> Response {
    let Ok(Json(request)) = request else {
        return wrong_operation();
    };
    let result = port.machine_token(&request).await;
    let response = match result.answer {
        Ok(answer) => (StatusCode::OK, Json(answer)).into_response(),
        Err(_) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    };
    attach_after_reply(response, &request.organization_id, result.after_reply)
}

async fn provision<Port: OrganizationSignInPort>(
    State(port): State<Arc<Port>>,
    request: Result<Json<ProvisionOrganization>, JsonRejection>,
) -> Response {
    let Ok(Json(request)) = request else {
        return wrong_operation();
    };
    let result = port.provision(&request).await;
    let response = match result.answer {
        Ok(answer) => (StatusCode::OK, Json(answer)).into_response(),
        Err(failure) => {
            use fleet_contracts::ProvisionFailure;
            match failure {
                ProvisionFailure::OrganizationMismatch => StatusCode::FORBIDDEN,
                ProvisionFailure::InvalidStatement => StatusCode::UNPROCESSABLE_ENTITY,
                ProvisionFailure::StaleStatement => StatusCode::CONFLICT,
                ProvisionFailure::Unavailable | ProvisionFailure::OutcomeUnknown => {
                    StatusCode::SERVICE_UNAVAILABLE
                }
            }
            .into_response()
        }
    };
    attach_after_reply(response, &request.organization_id, result.after_reply)
}

async fn statement_digest<Port: OrganizationSignInPort>(
    State(port): State<Arc<Port>>,
    request: Result<Json<ReadOrganizationStatementDigest>, JsonRejection>,
) -> Response {
    let Ok(Json(request)) = request else {
        return wrong_operation();
    };
    let result = port.digest(&request).await;
    let response = match result.answer {
        Ok(answer) => (StatusCode::OK, Json(answer)).into_response(),
        Err(failure) => {
            use fleet_contracts::DigestFailure;
            match failure {
                DigestFailure::OrganizationMismatch => StatusCode::FORBIDDEN,
                DigestFailure::Unprovisioned => StatusCode::NOT_FOUND,
                DigestFailure::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
            }
            .into_response()
        }
    };
    attach_after_reply(response, &request.organization_id, result.after_reply)
}

async fn authorization_revision<Port: OrganizationSignInPort>(
    State(port): State<Arc<Port>>,
    request: Result<Json<AuthorizationRevision>, JsonRejection>,
) -> Response {
    let Ok(Json(request)) = request else {
        return wrong_operation();
    };
    let result = port.revision(&request).await;
    let response = match result.answer {
        Ok(answer) => (StatusCode::OK, Json(answer)).into_response(),
        Err(failure) => failure_status(failure).into_response(),
    };
    attach_after_reply(response, request.organization_id(), result.after_reply)
}

/// Failure bodies are empty; only a 200 publishes a closed result.
fn failure_status(failure: AuthorizationRevisionFailure) -> StatusCode {
    match failure {
        AuthorizationRevisionFailure::OrganizationMismatch => StatusCode::FORBIDDEN,
        AuthorizationRevisionFailure::Conflict => StatusCode::CONFLICT,
        AuthorizationRevisionFailure::OrganizationFloorMissing => StatusCode::PRECONDITION_FAILED,
        AuthorizationRevisionFailure::Unavailable
        | AuthorizationRevisionFailure::OutcomeUnknown => StatusCode::SERVICE_UNAVAILABLE,
    }
}

fn wrong_operation() -> Response {
    (
        StatusCode::BAD_REQUEST,
        Json(ProvisioningRequestRefusal::WrongOperation),
    )
        .into_response()
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
enum ProvisioningRequestRefusal {
    WrongOperation,
}

// HTTP extensions must be cloneable. Even if a response is cloned only one
// writer can take the work, and no response bytes carry it.
#[derive(Clone)]
struct ReplyExtension(
    Arc<
        std::sync::Mutex<
            Option<(
                fleet_identity_protocol::OrganizationId,
                fleet_engine::AfterReply,
            )>,
        >,
    >,
);

pub(crate) fn attach_after_reply(
    mut response: Response,
    organization: &fleet_identity_protocol::OrganizationId,
    after: Option<fleet_engine::AfterReply>,
) -> Response {
    if let Some(after) = after {
        response
            .extensions_mut()
            .insert(ReplyExtension(Arc::new(std::sync::Mutex::new(Some((
                organization.clone(),
                after,
            ))))));
    }
    response
}

pub fn take_http_after_reply(
    response: &mut Response,
) -> Option<(
    fleet_identity_protocol::OrganizationId,
    fleet_engine::AfterReply,
)> {
    response
        .extensions_mut()
        .remove::<ReplyExtension>()?
        .0
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take()
}
