//! One bounded WebSocket. Notifications interleaved with an RPC keep their wire order.
use crate::server_lookup::{ByteStream, CodexServer, CodexServerRequest, ConnectionInputs};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{
    collections::{HashSet, VecDeque},
    sync::Arc,
    time::Duration,
};
use switchboard_harness_contracts::{
    HarnessSessionId, ProviderConfigOption, ProviderConfigValue, ProviderSettingChoice,
    ProviderSettingKind, ProviderSettingsCatalogRecord,
};
use tokio_tungstenite::{
    WebSocketStream, client_async_with_config,
    tungstenite::{Message, protocol::WebSocketConfig},
};
use vendor_protocol::codex::{self, CodexRequest};

#[derive(Debug, thiserror::Error)]
pub(crate) enum Failure {
    #[error("connection lost")]
    Lost,
    #[error("invalid Codex response")]
    Invalid,
    #[error("Codex refused the request")]
    Refused(i64, String),
    #[error("live elsewhere")]
    LiveElsewhere,
    #[error("no saved thread")]
    NotFound,
}

pub(crate) struct Connection {
    pub inputs: Arc<ConnectionInputs>,
    pub server: CodexServer,
    socket: WebSocketStream<Box<dyn ByteStream>>,
    pending: VecDeque<Value>,
}
const LIMIT: usize = 8 * 1024 * 1024;
impl Connection {
    pub async fn open(
        inputs: Arc<ConnectionInputs>,
        request: CodexServerRequest,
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
            pending: VecDeque::new(),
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
    async fn read(&mut self) -> Result<Value, Failure> {
        loop {
            match self.socket.next().await {
                Some(Ok(Message::Text(data))) => {
                    return serde_json::from_str(&data).map_err(|_| Failure::Invalid);
                }
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                _ => return Err(Failure::Lost),
            }
        }
    }
    pub async fn receive(&mut self) -> Result<Value, Failure> {
        if let Some(frame) = self.pending.pop_front() {
            return Ok(frame);
        }
        self.read().await
    }
    pub async fn call(&mut self, method: &str, params: Value) -> Result<Value, Failure> {
        let id = (self.inputs.next_id)().to_string();
        self.send(json!({"method":method,"params":params,"id":id}))
            .await?;
        let clock = self.inputs.clock.clone();
        router_clock::timeout(clock.as_ref(), Duration::from_secs(30), async {
            loop {
                let msg = self.read().await?;
                if msg.get("method").is_some() {
                    if self.pending.len() >= 512 {
                        return Err(Failure::Invalid);
                    }
                    self.pending.push_back(msg);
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
                return msg.get("result").cloned().ok_or(Failure::Invalid);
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
    ) -> Result<(), Failure> {
        let fields = params.as_object_mut().ok_or(Failure::Invalid)?;
        fields.insert("threadId".into(), json!(id.0));
        fields.insert("excludeTurns".into(), json!(true));
        match self.request::<codex::ThreadResumeParams>(params).await {
            Ok(result)
                if result.pointer("/thread/id").and_then(Value::as_str) == Some(id.0.as_str()) =>
            {
                Ok(())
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
    pub async fn catalogue(&mut self) -> Result<ProviderSettingsCatalogRecord, Failure> {
        let mut choices = Vec::new();
        let mut selected = None;
        let mut cursor = Value::Null;
        let mut seen = HashSet::new();
        loop {
            let page = self
                .request::<codex::ModelListParams>(json!({"limit":50,"cursor":cursor}))
                .await?;
            for model in page
                .get("data")
                .unwrap_or(&Value::Null)
                .as_array()
                .ok_or(Failure::Invalid)?
            {
                let value = model["id"].as_str().ok_or(Failure::Invalid)?.to_owned();
                if model["isDefault"] == true {
                    selected = Some(value.clone())
                }
                choices.push(ProviderSettingChoice {
                    label: model["displayName"].as_str().unwrap_or(&value).to_owned(),
                    value,
                });
            }
            cursor = page.get("nextCursor").unwrap_or(&Value::Null).clone();
            if cursor.is_null() {
                break;
            }
            if !cursor.is_string() || !seen.insert(cursor.clone()) {
                return Err(Failure::Invalid);
            }
        }
        let current = selected.ok_or(Failure::Invalid)?;
        Ok(ProviderSettingsCatalogRecord {
            config_options: vec![ProviderConfigOption {
                id: "model".into(),
                name: "Model".into(),
                category: Some(ProviderSettingKind::Model),
                current_value: ProviderConfigValue::Select(current),
                choices,
            }],
            ..Default::default()
        })
    }
}
