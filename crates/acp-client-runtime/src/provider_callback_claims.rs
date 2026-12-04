//! Claim inbound provider requests before the ACP SDK allocates response slots.

use agent_client_protocol::schema::v1::RequestId;
use serde_json::{Map, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Mutex, MutexGuard, PoisonError},
};

const CANCEL_REQUEST_METHOD: &str = "$/cancel_request";

/// One connection owns these claims. A completed write releases its exact request.
#[derive(Default)]
pub(crate) struct ProviderCallbackClaims(Mutex<ActiveCallbacks>);

#[derive(Clone, Debug)]
struct ActiveEntry {
    peer_id: RequestId,
    method: String,
    in_batch: bool,
}

#[derive(Default)]
struct ActiveCallbacks {
    by_peer: BTreeSet<(RequestId, String)>,
    by_sdk: BTreeMap<RequestId, ActiveEntry>,
}

impl ProviderCallbackClaims {
    fn active(&self) -> MutexGuard<'_, ActiveCallbacks> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    #[must_use]
    pub(crate) fn is_batch_request(&self, sdk_id: &RequestId) -> bool {
        self.active()
            .by_sdk
            .get(sdk_id)
            .is_some_and(|entry| entry.in_batch)
    }

    pub(crate) fn incoming(&self, frame: String) -> Option<String> {
        let Ok(mut value) = serde_json::from_str::<Value>(&frame) else {
            return Some(frame);
        };
        let mut active = self.active();
        let mut changed = false;
        if let Some(entries) = value.as_array_mut() {
            if entries.is_empty() {
                return Some(frame);
            }
            entries.retain_mut(|entry| active.retain_entry(entry, true, &mut changed));
            if entries.is_empty() {
                return None;
            }
        } else if !active.retain_entry(&mut value, false, &mut changed) {
            return None;
        }
        Some(if changed { value.to_string() } else { frame })
    }

    pub(crate) fn outgoing(&self, frame: String) -> (String, Vec<RequestId>) {
        let active = self.active();
        if active.by_sdk.is_empty() {
            return (frame, Vec::new());
        }
        let Ok(mut value) = serde_json::from_str::<Value>(&frame) else {
            return (frame, Vec::new());
        };
        let mut changed = false;
        let mut replies = Vec::new();
        let entries = match &mut value {
            Value::Array(entries) => entries.as_mut_slice(),
            single => std::slice::from_mut(single),
        };
        for response in entries.iter_mut().filter_map(Value::as_object_mut) {
            if response.contains_key("method")
                || !(response.contains_key("result") || response.contains_key("error"))
            {
                continue;
            }
            if let Some(sdk_id) = request_id(response)
                && let Some(entry) = active.by_sdk.get(&sdk_id)
            {
                if sdk_id != entry.peer_id {
                    response.insert("id".to_owned(), id_value(&entry.peer_id));
                    changed = true;
                }
                replies.push(sdk_id);
            }
        }
        (if changed { value.to_string() } else { frame }, replies)
    }

    pub(crate) fn flushed(&self, replies: Vec<RequestId>) {
        if replies.is_empty() {
            return;
        }
        let mut active = self.active();
        for id in replies {
            if let Some(entry) = active.by_sdk.remove(&id) {
                active.by_peer.remove(&(entry.peer_id, entry.method));
            }
        }
    }
}

impl ActiveCallbacks {
    fn retain_entry(&mut self, entry: &mut Value, in_batch: bool, changed: &mut bool) -> bool {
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
        // Responses do not carry the method. When different in-flight methods
        // reuse one wire ID, give the SDK a second ID to distinguish their replies.
        let sdk_id = if peer_id == RequestId::Null || self.by_sdk.contains_key(&peer_id) {
            let mut candidate = RequestId::Str(uuid::Uuid::now_v7().to_string());
            while self.by_sdk.contains_key(&candidate) {
                candidate = RequestId::Str(uuid::Uuid::now_v7().to_string());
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
                method: claim.1,
                in_batch,
            },
        );
        true
    }

    /// Renumbers `$/cancel_request` ONLY when `params.requestId` matches EXACTLY ONE open request.
    /// Zero or multiple open matches select NONE so an ambiguous cancel can never hit the wrong wait.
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
        let mut matches = self
            .by_sdk
            .iter()
            .filter(|(_, entry)| entry.peer_id == peer_id)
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

#[cfg(test)]
#[path = "provider_callback_claims_test.rs"]
mod tests;
