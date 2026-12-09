//! R3-1 (`sessions/DEL-23`): the fence a subscription's drop and its reading task share. When
//! the task wins and is still inside the sink's `link_lost`, a racing drop must not return
//! until that call has returned; afterwards no late firing reaches a session begun since.

use super::SinkFence;
use central_link_protocol::ticket_authority_feed::TicketAuthorityFeedFrame;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError, TryLockError};
use std::thread;
use switchboard_central_link::ticket_authority_lane::TicketAuthoritySink;
use workspace_ids::TicketAuthoritySyncId;

/// What the sink was told, in order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Told {
    LinkLostEntered,
    LinkLostReturned,
    Begun,
}

/// A sink whose `link_lost` announces itself and then waits to be let go.
struct HeldSink {
    told: Mutex<Vec<Told>>,
    entered: Mutex<Sender<()>>,
    release: Mutex<Receiver<()>>,
}

impl HeldSink {
    fn told(&self) -> Vec<Told> {
        self.told
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn record(&self, told: Told) {
        self.told
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(told);
    }
}

impl TicketAuthoritySink for HeldSink {
    fn begin(&self, _sync_id: TicketAuthoritySyncId) {
        self.record(Told::Begun);
    }

    fn link_lost(&self) {
        self.record(Told::LinkLostEntered);
        let _ = self
            .entered
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .send(());
        let _ = self
            .release
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .recv();
        self.record(Told::LinkLostReturned);
    }

    fn receive(&self, _frame: TicketAuthorityFeedFrame) -> bool {
        false
    }
}

#[test]
fn a_drop_racing_the_reading_task_returns_only_after_the_sink_is_fenced() {
    let (entered, task_inside) = channel();
    let (release, released) = channel();
    let sink = Arc::new(HeldSink {
        told: Mutex::new(Vec::new()),
        entered: Mutex::new(entered),
        release: Mutex::new(released),
    });
    let fence = Arc::new(SinkFence::new(Arc::clone(&sink) as _));

    // The reading task ends first and is held inside the sink's `link_lost`.
    let task = thread::spawn({
        let fence = Arc::clone(&fence);
        move || fence.fire()
    });
    task_inside.recv().expect("the task reached link_lost");
    // While that call runs, the fence is closed to every other firing.
    assert!(
        matches!(fence.unfenced.try_lock(), Err(TryLockError::WouldBlock)),
        "the fence was open while the task's link_lost was still running"
    );

    // The subscription is dropped on another thread meanwhile.
    let returned = Arc::new(AtomicBool::new(false));
    let drop_thread = thread::spawn({
        let (fence, sink, returned) =
            (Arc::clone(&fence), Arc::clone(&sink), Arc::clone(&returned));
        move || {
            fence.fire();
            returned.store(true, Ordering::SeqCst);
            sink.told()
        }
    });
    // Either the drop is held behind the running call, or it has returned past it.
    while fence.waiting.load(Ordering::SeqCst) == 0 && !returned.load(Ordering::SeqCst) {
        thread::yield_now();
    }
    assert!(
        !returned.load(Ordering::SeqCst),
        "the drop returned while the task's link_lost was still running"
    );

    // Once the task's call returns, the drop returns, and has seen the sink fenced.
    release
        .send(())
        .expect("the task is waiting to be released");
    let seen_by_drop = drop_thread.join().expect("the drop thread");
    task.join().expect("the task thread");
    assert_eq!(
        seen_by_drop,
        vec![Told::LinkLostEntered, Told::LinkLostReturned]
    );

    // A session begun after the drop returned is never cut by a late firing.
    let fresh: TicketAuthoritySyncId = "019f0000-0000-7000-8000-00000000f301"
        .parse()
        .expect("sync id");
    sink.begin(fresh);
    fence.fire();
    assert_eq!(
        sink.told(),
        vec![Told::LinkLostEntered, Told::LinkLostReturned, Told::Begun]
    );
}
