//! One bounded WebSocket. Notifications interleaved with an RPC keep their wire order.
use crate::server_lookup::{ByteStream, CodexServer, CodexServerRequest, ConnectionInputs};
use futures_util::{SinkExt, StreamExt};
use router_clock::ClockInstant;
use serde_json::{Value, json};
use std::{collections::VecDeque, sync::Arc, time::Duration};
use switchboard_harness_contracts::{HarnessSessionId, LifecycleRefusal, OpenAccess, OpenSetup};
use tokio_tungstenite::{
    WebSocketStream, client_async_with_config,
    tungstenite::{Message, protocol::WebSocketConfig},
};
use vendor_protocol::codex::{self, CodexRequest};

#[derive(Debug, thiserror::Error)]
pub(crate) enum Failure {
    #[error("connection lost")]
    Lost,
    #[error("Codex server changed")]
    Migrated,
    #[error("invalid Codex response")]
    Invalid,
    #[error("Codex refused the request")]
    Refused(i64, String),
    #[error("live elsewhere")]
    LiveElsewhere,
    #[error("no saved thread")]
    NotFound,
}

pub(crate) fn validate_setup(
    setup: &OpenSetup,
    inputs: &ConnectionInputs,
) -> Result<(), LifecycleRefusal> {
    if !setup.cwd.is_absolute()
        || setup
            .scratch_folder
            .as_ref()
            .is_some_and(|path| !path.is_absolute())
        || setup
            .work_roots
            .roots
            .iter()
            .any(|root| !root.is_absolute())
    {
        return Err(LifecycleRefusal::Encoding);
    }
    if setup.mcp_session_auth.is_some()
        && inputs.thread_configurator.is_none()
        && inputs.mcp_servers.is_empty()
    {
        return Err(LifecycleRefusal::OperationNotOffered);
    }
    Ok(())
}

pub(crate) async fn open_parameters(
    setup: &OpenSetup,
    inputs: &ConnectionInputs,
) -> Result<Value, LifecycleRefusal> {
    validate_setup(setup, inputs)?;
    if let Some(configurator) = &inputs.thread_configurator {
        let launch = configurator
            .configure(setup)
            .await
            .map_err(|()| LifecycleRefusal::Encoding)?;
        let profile = launch
            .config
            .get("default_permissions")
            .and_then(Value::as_str)
            .filter(|profile| !profile.is_empty())
            .ok_or(LifecycleRefusal::Encoding)?;
        return Ok(
            json!({"cwd":setup.cwd,"approvalPolicy":"on-request","approvalsReviewer":launch.approvals_reviewer,"permissions":profile,"config":launch.config}),
        );
    }
    let writable = setup.requested_access == Some(OpenAccess::WorkspaceWrite);
    let sandbox = if writable {
        "workspace-write"
    } else {
        "read-only"
    };
    let mut params = json!({"cwd":setup.cwd,"approvalPolicy":"on-request","approvalsReviewer":"auto_review","sandbox":sandbox});
    if writable && !setup.work_roots.roots.is_empty() {
        params
            .as_object_mut()
            .ok_or(LifecycleRefusal::Encoding)?
            .insert(
                "config".into(),
                json!({"sandbox_workspace_write":{"writable_roots":setup.work_roots.roots}}),
            );
    }
    if let Some(auth) = &setup.mcp_session_auth {
        let mut servers = serde_json::Map::new();
        for server in &inputs.mcp_servers {
            let config = json!({
                "url":server.url, "required":true, "default_tools_approval_mode":"approve",
                "http_headers":{"Authorization":format!("Bearer {}",auth.bearer_token())}
            });
            if servers.insert(server.name.clone(), config).is_some() {
                return Err(LifecycleRefusal::Encoding);
            }
        }
        params
            .as_object_mut()
            .ok_or(LifecycleRefusal::Encoding)?
            .entry("config")
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .ok_or(LifecycleRefusal::Encoding)?
            .insert("mcp_servers".into(), Value::Object(servers));
    }
    Ok(params)
}

pub(crate) struct Connection {
    pub inputs: Arc<ConnectionInputs>,
    pub server: CodexServer,
    bound_thread: Option<String>,
    socket: WebSocketStream<Box<dyn ByteStream>>,
    pending: VecDeque<(usize, ClockInstant, Value)>,
    pending_bytes: usize,
    pub skipped_notifications: usize,
}
pub(super) const LIMIT: usize = 8 * 1024 * 1024;
impl Connection {
    pub async fn open(
        inputs: Arc<ConnectionInputs>,
        request: CodexServerRequest,
    ) -> Result<Self, Failure> {
        Self::connect(inputs, request, None).await
    }
    pub async fn repair_socket(&self, session: HarnessSessionId) -> Result<Self, Failure> {
        Self::connect(
            self.inputs.clone(),
            CodexServerRequest::Existing(session),
            Some(&self.server),
        )
        .await
    }
    async fn connect(
        inputs: Arc<ConnectionInputs>,
        request: CodexServerRequest,
        prior: Option<&CodexServer>,
    ) -> Result<Self, Failure> {
        let fresh = !matches!(&request, CodexServerRequest::Existing(_));
        let server = inputs
            .lookup
            .server_for(request)
            .await
            .map_err(|_| Failure::Lost)?;
        if !server.liveness.is_alive() || server.claim.is_some() != fresh {
            return Err(Failure::Lost);
        }
        if prior.is_some_and(|old| {
            old.socket_path != server.socket_path
                || old.epoch != server.epoch
                || !old.liveness.is_alive()
        }) {
            return Err(Failure::Migrated);
        }
        let stream = inputs
            .connector
            .connect(&server.socket_path)
            .await
            .map_err(|_| Failure::Lost)?;
        let config = WebSocketConfig::default()
            .max_message_size(Some(LIMIT))
            .max_frame_size(Some(LIMIT));
        let (socket, _) = client_async_with_config("ws://localhost/", stream, Some(config))
            .await
            .map_err(|_| Failure::Lost)?;
        let mut link = Self {
            inputs,
            server,
            socket,
            bound_thread: None,
            pending: VecDeque::new(),
            pending_bytes: 0,
            skipped_notifications: 0,
        };
        let initialize = json!({
            "clientInfo":{"name":"codex_router","version":env!("CARGO_PKG_VERSION")},
            "capabilities":{"experimentalApi":true}
        });
        link.call("initialize", initialize).await?;
        link.send(json!({"method":"initialized"})).await?;
        Ok(link)
    }
    pub async fn send(&mut self, value: Value) -> Result<(), Failure> {
        let text = value.to_string();
        if text.len() > LIMIT {
            return Err(Failure::Invalid);
        }
        router_clock::timeout(
            self.inputs.clock.as_ref(),
            Duration::from_secs(10),
            self.socket.send(Message::Text(text.into())),
        )
        .await
        .map_err(|_| Failure::Lost)?
        .map_err(|_| Failure::Lost)
    }
    pub async fn read(&mut self) -> Result<(ClockInstant, Value), Failure> {
        loop {
            match self.socket.next().await {
                Some(Ok(Message::Text(data))) => {
                    let received_at = self.inputs.clock.monotonic_now();
                    let frame = serde_json::from_str(&data).map_err(|_| Failure::Invalid)?;
                    return Ok((received_at, frame));
                }
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                _ => return Err(Failure::Lost),
            }
        }
    }
    pub fn pop_buffered(&mut self) -> Option<(ClockInstant, Value)> {
        let (size, received_at, frame) = self.pending.pop_front()?;
        self.pending_bytes -= size;
        Some((received_at, frame))
    }
    // Progress can be recovered from a snapshot or final item. Never displace a turn
    // boundary or callback with a delta, even when the peer streams during a page RPC.
    async fn buffer(&mut self, received_at: ClockInstant, msg: Value) -> Result<(), Failure> {
        fn critical(frame: &Value) -> bool {
            frame.get("id").is_some()
                || matches!(
                    frame["method"].as_str(),
                    Some("turn/started" | "turn/completed" | "serverRequest/resolved")
                )
        }
        // Foreign callbacks must not take a slot or receive an overflow error on this socket.
        if msg.get("id").is_some()
            && let Some(thread) = self.bound_thread.as_deref()
            && msg.pointer("/params/threadId").and_then(Value::as_str) != Some(thread)
        {
            return Ok(());
        }
        let size = msg.to_string().len();
        while self.pending.len() >= 512 || self.pending_bytes.saturating_add(size) > LIMIT {
            if let Some(index) = self.pending.iter().position(|(_, _, item)| !critical(item)) {
                if let Some((bytes, _, _)) = self.pending.remove(index) {
                    self.pending_bytes -= bytes;
                }
                self.skipped_notifications += 1;
            } else if !critical(&msg) {
                self.skipped_notifications += 1;
                return Ok(());
            } else {
                // Control-only saturation: refuse excess callbacks explicitly.
                // A terminal notification displaces a request, never the reverse.
                let refused = if msg.get("id").is_some() {
                    Some(msg.clone())
                } else if let Some(position) = self
                    .pending
                    .iter()
                    .position(|(_, _, v)| v.get("id").is_some())
                {
                    self.pending.remove(position).map(|(bytes, _, request)| {
                        self.pending_bytes -= bytes;
                        request
                    })
                } else {
                    None
                };
                if let Some(request) = refused {
                    let id = request.get("id").ok_or(Failure::Invalid)?;
                    if let Some(thread) = self.bound_thread.as_deref()
                        && request.pointer("/params/threadId").and_then(Value::as_str)
                            == Some(thread)
                    {
                        self.send(json!({"id":id,"error":{"code":-32000,"message":"Codex callback buffer full"}})).await?;
                    }
                    self.skipped_notifications += 1;
                    if msg.get("id").is_some() {
                        return Ok(());
                    }
                } else {
                    // Only lifecycle notifications remain. Keep the most recent
                    // window, which includes the current turn's ending.
                    if let Some((bytes, _, _)) = self.pending.pop_front() {
                        self.pending_bytes -= bytes;
                        self.skipped_notifications += 1;
                    } else {
                        return Err(Failure::Invalid);
                    }
                }
            }
        }
        self.pending_bytes += size;
        self.pending.push_back((size, received_at, msg));
        Ok(())
    }
    pub async fn call(&mut self, method: &str, params: Value) -> Result<Value, Failure> {
        let id = (self.inputs.next_id)().to_string();
        self.send(json!({"method":method,"params":params,"id":id}))
            .await?;
        let clock = self.inputs.clock.clone();
        router_clock::timeout(clock.as_ref(), Duration::from_secs(30), async {
            loop {
                let (received_at, msg) = self.read().await?;
                if msg.get("method").is_some() {
                    self.buffer(received_at, msg).await?;
                    continue;
                }
                if msg.get("id").and_then(Value::as_str) != Some(id.as_str()) {
                    return Err(Failure::Invalid);
                }
                if let Some(error) = msg.get("error") {
                    return Err(Failure::Refused(
                        error["code"].as_i64().ok_or(Failure::Invalid)?,
                        error["message"].as_str().unwrap_or_default().to_owned(),
                    ));
                }
                let result = msg.get("result").ok_or(Failure::Invalid)?;
                if method == codex::ThreadStartParams::METHOD {
                    self.bound_thread = result
                        .pointer("/thread/id")
                        .and_then(Value::as_str)
                        .map(str::to_owned);
                }
                return Ok(result.clone());
            }
        })
        .await
        .map_err(|_| Failure::Lost)?
    }
    pub async fn request<R: CodexRequest>(&mut self, params: Value) -> Result<Value, Failure> {
        let request: R = serde_json::from_str(&params.to_string()).map_err(|_| Failure::Invalid)?;
        self.call(
            R::METHOD,
            serde_json::to_value(request).map_err(|_| Failure::Invalid)?,
        )
        .await
    }
    pub async fn resume(
        &mut self,
        id: &HarnessSessionId,
        mut params: Value,
    ) -> Result<Value, Failure> {
        self.bound_thread = Some(id.0.clone());
        let fields = params.as_object_mut().ok_or(Failure::Invalid)?;
        fields.insert("threadId".into(), json!(id.0));
        fields.insert("excludeTurns".into(), json!(true));
        match self.request::<codex::ThreadResumeParams>(params).await {
            Ok(result)
                if result.pointer("/thread/id").and_then(Value::as_str) == Some(id.0.as_str()) =>
            {
                Ok(result)
            }
            Ok(_) => Err(Failure::Invalid),
            Err(Failure::Refused(-32600, hint)) => {
                match self
                    .request::<codex::ThreadReadParams>(
                        json!({"threadId":id.0,"includeTurns":false}),
                    )
                    .await
                {
                    Ok(r)
                        if r.pointer("/thread/id").and_then(Value::as_str)
                            == Some(id.0.as_str())
                            && r.pointer("/thread/status/type").unwrap_or(&Value::Null)
                                == "notLoaded" =>
                    {
                        Err(Failure::LiveElsewhere)
                    }
                    Err(Failure::Refused(-32600, reason))
                        if reason.contains("no rollout") || reason.contains("not found") =>
                    {
                        Err(Failure::NotFound)
                    }
                    _ if hint.contains("active writer") => Err(Failure::LiveElsewhere),
                    _ if hint.contains("no rollout") => Err(Failure::NotFound),
                    _ => Err(Failure::Refused(-32600, hint)),
                }
            }
            Err(error) => Err(error),
        }
    }
}
