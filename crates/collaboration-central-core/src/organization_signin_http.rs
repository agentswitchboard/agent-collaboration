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
    match port.device_login(&request).await {
        Ok(answer) => (StatusCode::OK, Json(answer)).into_response(),
        Err(_) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}
async fn machine_token<Port: OrganizationSignInPort>(
    State(port): State<Arc<Port>>,
    request: Result<Json<fleet_contracts::DecideMachineToken>, JsonRejection>,
) -> Response {
    let Ok(Json(request)) = request else {
        return wrong_operation();
    };
    match port.machine_token(&request).await {
        Ok(answer) => (StatusCode::OK, Json(answer)).into_response(),
        Err(_) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}

async fn provision<Port: OrganizationSignInPort>(
    State(port): State<Arc<Port>>,
    request: Result<Json<ProvisionOrganization>, JsonRejection>,
) -> Response {
    let Ok(Json(request)) = request else {
        return wrong_operation();
    };
    match port.provision(&request).await {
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
    }
}

async fn statement_digest<Port: OrganizationSignInPort>(
    State(port): State<Arc<Port>>,
    request: Result<Json<ReadOrganizationStatementDigest>, JsonRejection>,
) -> Response {
    let Ok(Json(request)) = request else {
        return wrong_operation();
    };
    match port.digest(&request).await {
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
    }
}

async fn authorization_revision<Port: OrganizationSignInPort>(
    State(port): State<Arc<Port>>,
    request: Result<Json<AuthorizationRevision>, JsonRejection>,
) -> Response {
    let Ok(Json(request)) = request else {
        return wrong_operation();
    };
    match port.revision(&request).await {
        Ok(answer) => (StatusCode::OK, Json(answer)).into_response(),
        Err(failure) => failure_status(failure).into_response(),
    }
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
