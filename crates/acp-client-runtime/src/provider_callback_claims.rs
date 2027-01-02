//! Claim inbound provider requests before the ACP SDK allocates response slots.

use agent_client_protocol::schema::v1::RequestId;
use router_clock::RuntimeClock;
use serde_json::{Map, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};
use uuid::{ContextV7, Timestamp, Uuid};

const CANCEL_REQUEST_METHOD: &str = "$/cancel_request";
const MAX_SEEN_PEER_IDS: usize = 16_384;

/// One connection owns these claims. A completed write or silent release clears its exact request.
pub(crate) struct ProviderCallbackClaims {
    clock: Arc<dyn RuntimeClock>,
    active: Mutex<ActiveCallbacks>,
    wire: std::sync::Weak<crate::owner_wire::OwnerAcpWire>,
    pub(crate) settings: Arc<Mutex<crate::provider_settings_ingress::SettingsIngress>>,
}

#[derive(Clone, Debug)]
struct ActiveEntry {
    permission: Option<PermissionTool>,
    peer_id: RequestId,
    method: String,
    in_batch: bool,
    suppressed: bool,
}

struct ActiveCallbacks {
    by_peer: BTreeSet<(RequestId, String)>,
    by_sdk: BTreeMap<RequestId, ActiveEntry>,
    seen_peer_ids: BTreeSet<RequestId>,
    reused_peer_ids: BTreeSet<RequestId>,
    seen_overflowed: bool,
    uuid_context: ContextV7,
}

impl Default for ActiveCallbacks {
    fn default() -> Self {
        Self {
            by_peer: BTreeSet::new(),
            by_sdk: BTreeMap::new(),
            seen_peer_ids: BTreeSet::new(),
            reused_peer_ids: BTreeSet::new(),
            seen_overflowed: false,
            uuid_context: ContextV7::new(),
        }
    }
}

impl ProviderCallbackClaims {
    #[must_use]
    pub(crate) fn new(clock: Arc<dyn RuntimeClock>) -> Self {
        Self {
            clock,
            active: Mutex::new(ActiveCallbacks::default()),
            wire: std::sync::Weak::new(),
            settings: Arc::default(),
        }
    }

    pub(crate) fn with_wire(
        mut self,
        wire: std::sync::Weak<crate::owner_wire::OwnerAcpWire>,
    ) -> Self {
        self.wire = wire;
        self
    }
    fn active(&self) -> MutexGuard<'_, ActiveCallbacks> {
        self.active.lock().unwrap_or_else(PoisonError::into_inner)
    }

    #[must_use]
    pub(crate) fn is_batch_request(&self, sdk_id: &RequestId) -> bool {
        self.active()
            .by_sdk
            .get(sdk_id)
            .is_some_and(|entry| entry.in_batch)
    }

    /// Releases a non-batch claim silently so a later request may reuse `(peer_id, method)`.
    /// Preserves `seen_peer_ids` / `reused_peer_ids` so late bare cancels cannot hit a successor.
    pub(crate) fn retire_silent(&self, sdk_id: &RequestId) {
        let mut active = self.active();
        if let Some(entry) = active.by_sdk.remove(sdk_id)
            && !entry.suppressed
        {
            active.by_peer.remove(&(entry.peer_id, entry.method));
        }
    }

    /// Marks a batch member silently released: clears its `(peer_id, method)` claim immediately
    /// while keeping its `sdk_id` in `by_sdk` so `outgoing()` strips the SDK's automatic error
    /// element from the batch array without blocking or disturbing live siblings in the same batch.
    pub(crate) fn suppress_batch_member(&self, sdk_id: &RequestId) {
        let mut active = self.active();
        if let Some(entry) = active.by_sdk.get_mut(sdk_id)
            && !entry.suppressed
        {
            entry.suppressed = true;
            let key = (entry.peer_id.clone(), entry.method.clone());
            active.by_peer.remove(&key);
        }
    }

    /// Silently retires a non-batch claim or suppresses a batch member for an already-withdrawn
    /// peer callback so no ACP cancellation/refusal reply is emitted.
    pub(crate) fn retire_or_suppress_withdrawn(&self, sdk_id: &RequestId) {
        if self.is_batch_request(sdk_id) {
            self.suppress_batch_member(sdk_id);
        } else {
            self.retire_silent(sdk_id);
        }
    }

    pub(crate) fn incoming(&self, frame: String) -> Option<String> {
        let Ok(mut value) = serde_json::from_str::<Value>(&frame) else {
            return Some(frame);
        };
        let mut changed = crate::provider_usage::preserve_cost(&frame, &mut value);
        let settings_changed = self
            .settings
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .observe(&mut value, request_id);
        changed |= settings_changed;
        let mut active = self.active();
        if let Some(entries) = value.as_array_mut() {
            if entries.is_empty() {
                return Some(frame);
            }
            entries.retain_mut(|entry| {
                active.retain_entry(entry, true, self.clock.as_ref(), &mut changed, &self.wire)
            });
            if entries.is_empty() {
                return None;
            }
        } else if !active.retain_entry(
            &mut value,
            false,
            self.clock.as_ref(),
            &mut changed,
            &self.wire,
        ) {
            return None;
        }
        Some(if changed { value.to_string() } else { frame })
    }

    /// Rewrites renumbered SDK IDs back to peer IDs and strips any silently suppressed batch
    /// response elements. Returns `(None, replies)` when the entire frame was suppressed.
    pub(crate) fn outgoing(&self, frame: String) -> (Option<String>, Vec<RequestId>) {
        let active = self.active();
        if active.by_sdk.is_empty() {
            return (Some(frame), Vec::new());
        }
        let Ok(mut value) = serde_json::from_str::<Value>(&frame) else {
            return (Some(frame), Vec::new());
        };
        let mut changed = false;
        let mut replies = Vec::new();
        match &mut value {
            Value::Array(entries) => {
                entries.retain_mut(|entry| {
                    let Some(response) = entry.as_object_mut() else {
                        return true;
                    };
                    if response.contains_key("method")
                        || !(response.contains_key("result") || response.contains_key("error"))
                    {
                        return true;
                    }
                    if let Some(sdk_id) = request_id(response)
                        && let Some(claimed) = active.by_sdk.get(&sdk_id)
                    {
                        replies.push(sdk_id.clone());
                        if claimed.suppressed {
                            changed = true;
                            return false;
                        }
                        if let Some(tool) = &claimed.permission {
                            tool.observe(&self.wire, response);
                        }
                        if sdk_id != claimed.peer_id {
                            response.insert("id".to_owned(), id_value(&claimed.peer_id));
                            changed = true;
                        }
                    }
                    true
                });
                if entries.is_empty() && changed {
                    return (None, replies);
                }
            }
            single => {
                if let Some(response) = single.as_object_mut()
                    && !response.contains_key("method")
                    && (response.contains_key("result") || response.contains_key("error"))
                    && let Some(sdk_id) = request_id(response)
                    && let Some(claimed) = active.by_sdk.get(&sdk_id)
                {
                    replies.push(sdk_id.clone());
                    if claimed.suppressed {
                        return (None, replies);
                    }
                    if let Some(tool) = &claimed.permission {
                        tool.observe(&self.wire, response);
                    }
                    if sdk_id != claimed.peer_id {
                        response.insert("id".to_owned(), id_value(&claimed.peer_id));
                        changed = true;
                    }
                }
            }
        }
        (
            Some(if changed { value.to_string() } else { frame }),
            replies,
        )
    }

    pub(crate) fn flushed(&self, replies: Vec<RequestId>) {
        if replies.is_empty() {
            return;
        }
        let mut active = self.active();
        for id in replies {
            if let Some(entry) = active.by_sdk.remove(&id)
                && !entry.suppressed
            {
                active.by_peer.remove(&(entry.peer_id, entry.method));
            }
        }
    }
}

impl ActiveCallbacks {
    fn mint_sdk_id(&self, clock: &dyn RuntimeClock) -> RequestId {
        let now = clock.utc_now();
        let secs = u64::try_from(now.timestamp()).unwrap_or(0);
        let nanos = now.timestamp_subsec_nanos();
        let ts = Timestamp::from_unix(&self.uuid_context, secs, nanos);
        RequestId::Str(Uuid::new_v7(ts).hyphenated().to_string())
    }

    fn record_seen_peer_id(&mut self, peer_id: &RequestId) {
        if self.seen_peer_ids.contains(peer_id) {
            self.reused_peer_ids.insert(peer_id.clone());
            return;
        }
        if self.seen_peer_ids.len() >= MAX_SEEN_PEER_IDS {
            self.seen_overflowed = true;
            return;
        }
        self.seen_peer_ids.insert(peer_id.clone());
    }

    fn retain_entry(
        &mut self,
        entry: &mut Value,
        in_batch: bool,
        clock: &dyn RuntimeClock,
        changed: &mut bool,
        wire: &std::sync::Weak<crate::owner_wire::OwnerAcpWire>,
    ) -> bool {
        let Some(message) = entry.as_object_mut() else {
            return true;
        };
        let Some(method) = message.get("method").and_then(Value::as_str) else {
            return true;
        };
        if method == CANCEL_REQUEST_METHOD && !message.contains_key("id") {
            return self.retain_cancel_notification(message, changed);
        }
        let Some(peer_id) = request_id(message) else {
            return true;
        };
        if message.get("jsonrpc").and_then(Value::as_str) != Some("2.0")
            || message.get("params").is_some_and(|params| {
                !(params.is_object() || params.is_array() || params.is_null())
            })
        {
            return true;
        }
        let claim = (peer_id.clone(), method.to_owned());
        if !self.by_peer.insert(claim.clone()) {
            *changed = true;
            return false;
        }
        self.record_seen_peer_id(&peer_id);
        // Responses do not carry the method. When different in-flight methods
        // reuse one wire ID, give the SDK a second ID to distinguish their replies.
        let sdk_id = if peer_id == RequestId::Null || self.by_sdk.contains_key(&peer_id) {
            let mut candidate = self.mint_sdk_id(clock);
            while self.by_sdk.contains_key(&candidate) {
                candidate = self.mint_sdk_id(clock);
            }
            message.insert("id".to_owned(), id_value(&candidate));
            *changed = true;
            candidate
        } else {
            peer_id.clone()
        };
        self.by_sdk.insert(
            sdk_id,
            ActiveEntry {
                peer_id,
                permission: PermissionTool::capture(wire, &claim.1, message),
                method: claim.1,
                in_batch,
                suppressed: false,
            },
        );
        true
    }

    /// Renumbers `$/cancel_request` ONLY when `params.requestId` has NEVER been reused on this
    /// connection AND matches EXACTLY ONE active (non-suppressed) open request.
    fn retain_cancel_notification(
        &self,
        message: &mut Map<String, Value>,
        changed: &mut bool,
    ) -> bool {
        if message.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
            return true;
        }
        let Some(params) = message.get_mut("params").and_then(Value::as_object_mut) else {
            *changed = true;
            return false;
        };
        let Some(peer_id) = id_from_field(params, "requestId") else {
            *changed = true;
            return false;
        };
        if self.reused_peer_ids.contains(&peer_id) {
            *changed = true;
            return false;
        }
        if self.seen_overflowed && !self.seen_peer_ids.contains(&peer_id) {
            *changed = true;
            return false;
        }
        let mut matches = self
            .by_sdk
            .iter()
            .filter(|(_, entry)| !entry.suppressed && entry.peer_id == peer_id)
            .map(|(sdk_id, _)| sdk_id);
        let Some(exact_sdk_id) = matches.next().cloned() else {
            *changed = true;
            return false;
        };
        if matches.next().is_some() {
            // Ambiguous: more than one open request shares this peer_id -> select none.
            *changed = true;
            return false;
        }
        if exact_sdk_id != peer_id {
            params.insert("requestId".to_owned(), id_value(&exact_sdk_id));
            *changed = true;
        }
        true
    }
}

fn request_id(message: &Map<String, Value>) -> Option<RequestId> {
    id_from_field(message, "id")
}

fn id_from_field(message: &Map<String, Value>, key: &str) -> Option<RequestId> {
    match message.get(key)? {
        Value::Null => Some(RequestId::Null),
        Value::Number(number) => number.as_i64().map(RequestId::Number),
        Value::String(text) => Some(RequestId::Str(text.clone())),
        _ => None,
    }
}

fn id_value(id: &RequestId) -> Value {
    match id {
        RequestId::Null => Value::Null,
        RequestId::Number(number) => Value::from(*number),
        RequestId::Str(text) => Value::String(text.clone()),
    }
}

#[derive(Clone, Debug)]
struct PermissionTool {
    run: crate::acp_transport::TransportRun,
    tool: String,
    rejects: Vec<String>,
}
impl PermissionTool {
    fn capture(
        wire: &std::sync::Weak<crate::owner_wire::OwnerAcpWire>,
        method: &str,
        message: &Map<String, Value>,
    ) -> Option<Self> {
        if method != "session/request_permission" {
            return None;
        }
        let params = message.get("params")?;
        let run = wire
            .upgrade()?
            .route_for_session(params.get("sessionId")?.as_str()?)?;
        Some(Self {
            run,
            tool: params.pointer("/toolCall/toolCallId")?.as_str()?.into(),
            rejects: params
                .get("options")?
                .as_array()?
                .iter()
                .filter(|option| {
                    matches!(
                        option.get("kind").and_then(Value::as_str),
                        Some("reject_once" | "reject_always")
                    )
                })
                .filter_map(|option| Some(option.get("optionId")?.as_str()?.to_owned()))
                .collect(),
        })
    }
    // Observe the actual SDK response after suppression and before it goes to the peer.
    fn observe(
        &self,
        wire: &std::sync::Weak<crate::owner_wire::OwnerAcpWire>,
        response: &Map<String, Value>,
    ) {
        let Some(outcome) = response
            .get("result")
            .and_then(|result| result.get("outcome"))
        else {
            return;
        };
        let declined = match outcome.get("outcome").and_then(Value::as_str) {
            Some("cancelled") => true,
            Some("selected") => outcome
                .get("optionId")
                .and_then(Value::as_str)
                .is_some_and(|id| self.rejects.iter().any(|reject| reject == id)),
            _ => false,
        };
        if declined
            && let Some(wire) = wire.upgrade()
            && wire.session_for_route(self.run).is_some()
        {
            wire.declined_tools
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .entry(self.run)
                .or_default()
                .insert(self.tool.clone());
        }
    }
}

#[cfg(test)]
#[path = "provider_callback_claims_test.rs"]
mod tests;
