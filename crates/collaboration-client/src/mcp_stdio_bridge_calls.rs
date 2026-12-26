//! The client's requests under way, so one it gives up is closed at the endpoint.

use serde_json::Value;
use std::sync::{Arc, Mutex, PoisonError};
use tokio_util::sync::CancellationToken;

#[derive(Clone, Default)]
pub(super) struct CallsInFlight(Arc<Mutex<Calls>>);

#[derive(Default)]
struct Calls {
    running: Vec<(u64, Value, CancellationToken)>,
    last: u64,
}

/// One message under way. A notification has no id and cannot be given up.
pub(super) struct CallInFlight {
    number: Option<u64>,
    calls: CallsInFlight,
    given_up: CancellationToken,
}

impl CallsInFlight {
    pub(super) fn begin(&self, id: Option<Value>) -> CallInFlight {
        let given_up = CancellationToken::new();
        let number = id.map(|id| {
            let mut calls = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            calls.last += 1;
            let number = calls.last;
            calls.running.push((number, id, given_up.clone()));
            number
        });
        CallInFlight {
            number,
            calls: self.clone(),
            given_up,
        }
    }

    pub(super) fn cancel(&self, id: &Value) {
        let calls = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        for (_, held, given_up) in &calls.running {
            if held == id {
                given_up.cancel();
            }
        }
    }
}

impl CallInFlight {
    pub(super) async fn cancelled(&self) {
        self.given_up.cancelled().await;
    }
}

impl Drop for CallInFlight {
    fn drop(&mut self) {
        let Some(ended) = self.number else { return };
        self.calls
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .running
            .retain(|(number, _, _)| *number != ended);
    }
}

/// The request a `notifications/cancelled` message gives up.
pub(super) fn cancelled_id(message: &Value) -> Option<&Value> {
    (message.get("method")?.as_str() == Some("notifications/cancelled"))
        .then(|| message.get("params")?.get("requestId"))
        .flatten()
}
