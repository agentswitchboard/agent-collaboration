//! Atomically subscribe a skipped unit while observing its turn is busy.
//! The holder releases the lock before notifying, and can transfer the
//! notification to the response writer without keeping the lock.
use std::sync::{Arc, Mutex, PoisonError};
use tokio::sync::watch;

#[derive(Default)]
pub(crate) struct TurnRelease(Mutex<Subscribers>);

#[derive(Default)]
struct Subscribers {
    holder: Option<watch::Sender<()>>,
    writer: Option<watch::Receiver<()>>,
}

pub struct BusyTurn(watch::Receiver<()>);
impl BusyTurn {
    pub async fn released(mut self) {
        // Closing the last sender also covers cancellation of the holder.
        let _ = self.0.changed().await;
    }
}

#[derive(Default)]
#[must_use]
pub struct ReplyTurns(Arc<Mutex<Vec<watch::Sender<()>>>>);

pub(crate) struct HeldTurn<Guard> {
    guard: Option<Guard>,
    release: Arc<TurnRelease>,
    reply: Option<ReplyTurns>,
}

impl TurnRelease {
    pub fn held<Guard>(self: &Arc<Self>, guard: Guard) -> HeldTurn<Guard> {
        HeldTurn {
            guard: Some(guard),
            release: self.clone(),
            reply: None,
        }
    }

    pub fn try_take<Guard>(
        self: &Arc<Self>,
        take: impl FnOnce() -> Option<Guard>,
    ) -> Result<HeldTurn<Guard>, BusyTurn> {
        let mut waiting = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        // A pass woken by another unit must not overtake the earlier
        // holder's reply even if that holder has released its actual lock.
        if let Some(writer) = &waiting.writer
            && writer.has_changed().is_ok()
        {
            return Err(BusyTurn(writer.clone()));
        }
        waiting.writer = None;
        match take() {
            Some(guard) => Ok(self.held(guard)),
            None => Err(BusyTurn(
                waiting
                    .holder
                    .get_or_insert_with(|| watch::channel(()).0)
                    .subscribe(),
            )),
        }
    }
}

impl<Guard> HeldTurn<Guard> {
    pub fn before_reply(&mut self, reply: &ReplyTurns) {
        self.reply = Some(ReplyTurns(reply.0.clone()));
    }
}

impl<Guard> Drop for HeldTurn<Guard> {
    fn drop(&mut self) {
        let mut waiting = self
            .release
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        drop(self.guard.take());
        if let Some(signal) = waiting.holder.take()
            && let Some(reply) = &self.reply
        {
            waiting.writer = Some(signal.subscribe());
            reply
                .0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(signal);
        }
    }
}

#[cfg(test)]
#[path = "turn_release_test.rs"]
mod tests;
