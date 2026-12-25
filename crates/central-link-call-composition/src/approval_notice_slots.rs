//! The Mac admits eight notices. A waiting notice owns a FIFO place until it starts or is cancelled.
use std::{
    collections::VecDeque,
    future::poll_fn,
    sync::{Arc, Mutex, PoisonError},
    task::{Poll, Waker},
};

const NOTICE_LIMIT: usize = 8;

#[derive(Default)]
struct Slots {
    open: usize,
    waiting: VecDeque<(Arc<()>, Waker)>,
}

#[derive(Default)]
pub(super) struct NoticeSlots(Mutex<Slots>);

pub(super) struct NoticePermit<'a> {
    slots: &'a NoticeSlots,
    key: Arc<()>,
    open: bool,
}

impl NoticeSlots {
    pub(super) async fn acquire(&self) -> NoticePermit<'_> {
        let mut permit = NoticePermit {
            slots: self,
            key: Arc::new(()),
            open: false,
        };
        poll_fn(|cx| {
            let mut slots = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            let first = slots
                .waiting
                .front()
                .is_none_or(|(key, _)| Arc::ptr_eq(key, &permit.key));
            if first && slots.open < NOTICE_LIMIT {
                slots.waiting.pop_front();
                slots.open += 1;
                permit.open = true;
                let next = slots.waiting.front().map(|(_, wake)| wake.clone());
                drop(slots);
                if let Some(next) = next {
                    next.wake();
                }
                return Poll::Ready(());
            }
            if let Some((_, wake)) = slots
                .waiting
                .iter_mut()
                .find(|(key, _)| Arc::ptr_eq(key, &permit.key))
            {
                wake.clone_from(cx.waker());
            } else {
                slots
                    .waiting
                    .push_back((permit.key.clone(), cx.waker().clone()));
            }
            Poll::Pending
        })
        .await;
        permit
    }
}

impl Drop for NoticePermit<'_> {
    fn drop(&mut self) {
        let mut slots = self.slots.0.lock().unwrap_or_else(PoisonError::into_inner);
        if self.open {
            slots.open -= 1;
        } else {
            slots
                .waiting
                .retain(|(key, _)| !Arc::ptr_eq(key, &self.key));
        }
        let next = slots.waiting.front().map(|(_, wake)| wake.clone());
        drop(slots);
        if let Some(next) = next {
            next.wake();
        }
    }
}

#[cfg(test)]
#[path = "approval_notice_slots_test.rs"]
mod tests;
