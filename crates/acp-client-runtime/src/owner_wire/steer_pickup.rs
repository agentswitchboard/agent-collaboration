//! A queued steer settles at its echo or the loss of its exact run and turn.
//! The SDK can deliver the echo before the RPC reply.
use super::{DispatchAuthorization, DispatchResult, ReservedWorkReply, TransportRun, TurnId};
use std::sync::{Arc, Mutex};
use switchboard_harness_contracts::{WireOutcome, WorkReply};

pub(super) fn pending_reply(body: &serde_json::Value) -> bool {
    match body.get("outcome").and_then(serde_json::Value::as_str) {
        Some("queued") => true,
        Some("injected") => body.get("queued").and_then(serde_json::Value::as_bool) == Some(true),
        _ => false,
    }
}

type Reply = (DispatchAuthorization, ReservedWorkReply);
#[derive(Default)]
pub(super) struct Pickups(Mutex<Vec<Arc<Entry>>>);
struct Entry {
    run: TransportRun,
    turn: TurnId,
    text: String,
    state: Mutex<Status>,
}
enum Status {
    Sent,
    Waiting(Reply),
    Settled(bool),
}
pub(super) struct Pickup {
    registry: Arc<Pickups>,
    entry: Arc<Entry>,
    waiting: bool,
}
impl Pickup {
    pub(super) fn new(
        registry: Arc<Pickups>,
        run: TransportRun,
        turn: TurnId,
        text: String,
    ) -> Self {
        Self {
            registry,
            entry: Arc::new(Entry {
                run,
                turn,
                text,
                state: Mutex::new(Status::Sent),
            }),
            waiting: false,
        }
    }
    pub(super) fn sent(&self) {
        self.registry.entries().push(self.entry.clone());
    }
    pub(super) fn queued(
        mut self,
        authorization: DispatchAuthorization,
        completion: ReservedWorkReply,
    ) {
        let mut state = self
            .entry
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Status::Settled(seen) = *state {
            drop(state);
            finish((authorization, completion), seen);
        } else {
            *state = Status::Waiting((authorization, completion));
            self.waiting = true;
        }
    }
}
impl Drop for Pickup {
    fn drop(&mut self) {
        if !self.waiting {
            self.registry
                .entries()
                .retain(|entry| !Arc::ptr_eq(entry, &self.entry));
        }
    }
}
impl Pickups {
    fn entries(&self) -> std::sync::MutexGuard<'_, Vec<Arc<Entry>>> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
    pub(super) fn echo(&self, run: TransportRun, turn: TurnId, text: &str) {
        let mut entries = self.entries();
        if let Some(index) = entries
            .iter()
            .position(|e| e.run == run && e.turn == turn && e.text == text)
        {
            let entry = entries.remove(index);
            drop(entries);
            entry.settle(true);
        }
    }
    pub(super) fn end(&self, run: TransportRun, turn: Option<TurnId>) {
        let lost: Vec<_> = self
            .entries()
            .extract_if(.., |entry| {
                entry.run == run && turn.is_none_or(|id| id == entry.turn)
            })
            .collect();
        for entry in lost {
            entry.settle(false);
        }
    }
}
impl Entry {
    fn settle(&self, seen: bool) {
        let prior = std::mem::replace(
            &mut *self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
            Status::Settled(seen),
        );
        if let Status::Waiting(reply) = prior {
            finish(reply, seen);
        }
    }
}
fn finish((authorization, completion): Reply, seen: bool) {
    let result = if seen {
        DispatchResult::SteerFinished {
            authorization,
            outcome: WireOutcome::Confirmed(()),
        }
    } else {
        DispatchResult::SteerNeedsPrompt(authorization)
    };
    completion.send(WorkReply::Dispatch(result));
}

#[cfg(test)]
#[path = "steer_pickup_test.rs"]
mod tests;
