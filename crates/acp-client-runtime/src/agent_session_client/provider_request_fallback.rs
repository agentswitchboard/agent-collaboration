//! Connection-level answer for agent requests that no implemented handler owns.

use agent_client_protocol::{Agent, ConnectionTo, Dispatch, Error, HandleDispatchFrom, Handled};
use std::sync::Arc;

pub(super) struct ProviderRequestSessionGuard {
    wire: Arc<crate::owner_wire::OwnerAcpWire>,
    callback_claims: Arc<crate::provider_callback_claims::ProviderCallbackClaims>,
}

impl ProviderRequestSessionGuard {
    pub(super) fn new(
        wire: Arc<crate::owner_wire::OwnerAcpWire>,
        callback_claims: Arc<crate::provider_callback_claims::ProviderCallbackClaims>,
    ) -> Self {
        Self {
            wire,
            callback_claims,
        }
    }
}

impl HandleDispatchFrom<Agent> for ProviderRequestSessionGuard {
    async fn handle_dispatch_from(
        &mut self,
        message: Dispatch,
        _connection: ConnectionTo<Agent>,
    ) -> Result<Handled<Dispatch>, Error> {
        if let Dispatch::Request(request, responder) = message {
            let session_id = request
                .params()
                .get("sessionId")
                .and_then(serde_json::Value::as_str);
            if let Some(session_id) = session_id
                && self.wire.route_for_session(session_id).is_none()
            {
                if responder.cancellation().is_cancelled() {
                    self.callback_claims
                        .retire_or_suppress_withdrawn(responder.id());
                    drop(responder);
                    return Ok(Handled::Yes);
                }
                let refusal = if request.method() == "session/request_permission"
                    && self.wire.provisional_permissions.is_provisional(session_id)
                {
                    let mut refusal = Error::request_cancelled();
                    refusal.message = "not registered yet".to_owned();
                    refusal
                } else {
                    Error::method_not_found()
                };
                responder.respond_with_error(refusal)?;
                return Ok(Handled::Yes);
            }
            return Ok(Handled::No {
                message: Dispatch::Request(request, responder),
                retry: false,
            });
        }
        Ok(Handled::No {
            message,
            retry: false,
        })
    }

    fn describe_chain(&self) -> impl std::fmt::Debug {
        "ProviderRequestSessionGuard"
    }
}

pub(super) struct ProviderRequestFallback {
    callback_claims: Arc<crate::provider_callback_claims::ProviderCallbackClaims>,
}

impl ProviderRequestFallback {
    pub(super) fn new(
        callback_claims: Arc<crate::provider_callback_claims::ProviderCallbackClaims>,
    ) -> Self {
        Self { callback_claims }
    }
}

impl HandleDispatchFrom<Agent> for ProviderRequestFallback {
    async fn handle_dispatch_from(
        &mut self,
        message: Dispatch,
        _connection: ConnectionTo<Agent>,
    ) -> Result<Handled<Dispatch>, Error> {
        match message {
            Dispatch::Request(_, responder) => {
                if responder.cancellation().is_cancelled() {
                    self.callback_claims
                        .retire_or_suppress_withdrawn(responder.id());
                    drop(responder);
                    return Ok(Handled::Yes);
                }
                responder.respond_with_error(Error::method_not_found())?;
                Ok(Handled::Yes)
            }
            Dispatch::Notification(_) | Dispatch::Response(_, _) => Ok(Handled::No {
                message,
                retry: false,
            }),
        }
    }

    fn describe_chain(&self) -> impl std::fmt::Debug {
        "ProviderRequestFallback"
    }
}
