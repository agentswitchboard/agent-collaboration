use crate::{
    CodexAdapterError as Error, ProfileHomeSpec,
    wire::{self, CodexWireNotification, JsonRpcFrame, invalid},
};
use codex_native_integration::{NativeConnectionError, NativeProtocolConnection};
use router_clock::{RuntimeClock, timeout};
use serde_json::Value;
use std::{sync::Arc, time::Duration};
use switchboard_account_contracts::HarnessAuthMethod;
use vendor_protocol::codex::{CodexRequest, LoginAccountParams};

pub trait CodexRpcTransport: Send + Sync {
    fn request(
        &mut self,
        method: &str,
        params: Value,
    ) -> impl Future<Output = Result<Value, Error>> + Send;
    fn next_notification(
        &mut self,
    ) -> impl Future<Output = Result<Option<CodexWireNotification>, Error>> + Send;
}
pub trait CodexTransportConnector: Send + Sync {
    type Transport: CodexRpcTransport;
    fn connect(
        &self,
        spec: &ProfileHomeSpec,
    ) -> impl Future<Output = Result<Self::Transport, Error>> + Send;
    /// Whether connecting starts the account's own server when it does not run. That start
    /// prepares the account's folder itself.
    fn starts_the_server(&self) -> bool {
        false
    }
}

pub struct UnixSocketCodexConnector {
    clock: Arc<dyn RuntimeClock>,
    wait: Option<Duration>,
}

impl UnixSocketCodexConnector {
    pub fn new(clock: Arc<dyn RuntimeClock>, wait: Duration) -> Self {
        Self {
            clock,
            wait: Some(wait),
        }
    }
    pub(crate) fn for_login(clock: Arc<dyn RuntimeClock>) -> Self {
        Self { clock, wait: None }
    }
}
pub struct UnixSocketCodexTransport {
    auth_method: HarnessAuthMethod,
    connection: NativeProtocolConnection,
    clock: Arc<dyn RuntimeClock>,
    wait: Option<Duration>,
}

async fn await_transport<T>(
    clock: &dyn RuntimeClock,
    wait: Option<Duration>,
    work: impl Future<Output = Result<T, NativeConnectionError>>,
) -> Result<T, Error> {
    match wait {
        Some(limit) => timeout(clock, limit, work)
            .await
            .map_err(|_| Error::RequestTimedOut)?,
        None => work.await,
    }
    .map_err(native_error)
}

fn native_error(error: NativeConnectionError) -> Error {
    match error {
        NativeConnectionError::InvalidInput
        | NativeConnectionError::Protocol
        | NativeConnectionError::Rejected { .. } => invalid("native request rejected"),
        NativeConnectionError::Unavailable
        | NativeConnectionError::UnavailableWithCause(_)
        | NativeConnectionError::OutcomeUnknown
        | NativeConnectionError::OutcomeUnknownWithCause(_) => Error::TransportUnavailable,
    }
}

impl CodexTransportConnector for UnixSocketCodexConnector {
    type Transport = UnixSocketCodexTransport;
    async fn connect(&self, spec: &ProfileHomeSpec) -> Result<Self::Transport, Error> {
        let connection = await_transport(
            &*self.clock,
            self.wait,
            NativeProtocolConnection::connect(&spec.socket_path),
        )
        .await?;
        Ok(UnixSocketCodexTransport {
            auth_method: spec.auth_method,
            connection,
            clock: self.clock.clone(),
            wait: self.wait,
        })
    }
}

impl CodexRpcTransport for UnixSocketCodexTransport {
    async fn request(&mut self, method: &str, params: Value) -> Result<Value, Error> {
        if method == LoginAccountParams::METHOD {
            let auth_method = match params.get("type").and_then(Value::as_str) {
                Some("chatgptAuthTokens") => return Err(Error::ForbiddenAuthTokenInjection),
                Some("chatgptDeviceCode")
                    if params.as_object().is_some_and(|map| map.len() == 1) =>
                {
                    HarnessAuthMethod::OAuth
                }
                Some("apiKey") if params.as_object().is_some_and(|map| map.len() == 2) => {
                    wire::validate_api_key(
                        params
                            .get("apiKey")
                            .and_then(Value::as_str)
                            .ok_or_else(|| invalid("missing API key"))?,
                    )?;
                    HarnessAuthMethod::ApiKey
                }
                _ => return Err(invalid("unsupported login request")),
            };
            if auth_method != self.auth_method {
                return Err(Error::UnsupportedAuthMethod);
            }
        }
        let mut result = await_transport(
            &*self.clock,
            self.wait,
            self.connection.request(method, params),
        )
        .await?;
        // Count bytes without creating another plaintext copy of a status response.
        let mut size = SizeLimit(wire::MAX_FRAME);
        if serde_json::to_writer(&mut size, &result).is_err() {
            if let Some(Value::String(secret)) = result.get_mut("authToken") {
                zeroize::Zeroize::zeroize(secret);
            }
            return Err(invalid("oversized result"));
        }
        Ok(result)
    }
    async fn next_notification(&mut self) -> Result<Option<CodexWireNotification>, Error> {
        let message =
            await_transport(&*self.clock, self.wait, self.connection.next_message()).await?;
        let frame = serde_json::to_vec(&message).map_err(|_| invalid("notification"))?;
        let JsonRpcFrame::Notification(notification) = wire::decode_json_rpc_response(&frame)?
        else {
            return Err(invalid("expected notification"));
        };
        Ok(Some(notification))
    }
}

pub(crate) async fn request_typed<R: CodexRequest>(
    transport: &mut impl CodexRpcTransport,
    params: R,
) -> Result<R::Response, Error> {
    let body = serde_json::to_value(params).map_err(|_| invalid("request params"))?;
    let result = transport.request(R::METHOD, body).await?;
    let bytes =
        zeroize::Zeroizing::new(serde_json::to_vec(&result).map_err(|_| invalid("response"))?);
    if bytes.len() > wire::MAX_FRAME {
        return Err(invalid("oversized result"));
    }
    R::decode_response(&bytes).map_err(|_| invalid("invalid result"))
}

struct SizeLimit(usize);

impl std::io::Write for SizeLimit {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0 = self
            .0
            .checked_sub(bytes.len())
            .ok_or(std::io::ErrorKind::InvalidData)?;
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
