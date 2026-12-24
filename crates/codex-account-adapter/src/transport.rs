use crate::{
    CodexAdapterError as Error, ProfileHomeSpec,
    wire::{self, CodexWireNotification, JsonRpcFrame, invalid},
};
use codex_native_integration::{NativeConnectionError, NativeProtocolConnection};
use router_clock::{RuntimeClock, timeout};
use serde_json::Value;
use std::{sync::Arc, time::Duration};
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
}

pub struct UnixSocketCodexConnector {
    clock: Arc<dyn RuntimeClock>,
    wait: Duration,
}

impl UnixSocketCodexConnector {
    pub fn new(clock: Arc<dyn RuntimeClock>, wait: Duration) -> Self {
        Self { clock, wait }
    }
}
pub struct UnixSocketCodexTransport {
    connection: NativeProtocolConnection,
    clock: Arc<dyn RuntimeClock>,
    wait: Duration,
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
        let connection = timeout(
            &*self.clock,
            self.wait,
            NativeProtocolConnection::connect(&spec.socket_path),
        )
        .await
        .map_err(|_| Error::RequestTimedOut)?
        .map_err(native_error)?;
        Ok(UnixSocketCodexTransport {
            connection,
            clock: self.clock.clone(),
            wait: self.wait,
        })
    }
}

impl CodexRpcTransport for UnixSocketCodexTransport {
    async fn request(&mut self, method: &str, params: Value) -> Result<Value, Error> {
        if method == LoginAccountParams::METHOD {
            if params.get("type").and_then(Value::as_str) == Some("chatgptAuthTokens") {
                return Err(Error::ForbiddenAuthTokenInjection);
            }
            if params != serde_json::json!({"type":"chatgptDeviceCode"}) {
                return Err(invalid("expected device code request"));
            }
        }
        let mut result = timeout(
            &*self.clock,
            self.wait,
            self.connection.request(method, params),
        )
        .await
        .map_err(|_| Error::RequestTimedOut)?
        .map_err(native_error)?;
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
        let message = timeout(&*self.clock, self.wait, self.connection.next_message())
            .await
            .map_err(|_| Error::RequestTimedOut)?
            .map_err(native_error)?;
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
