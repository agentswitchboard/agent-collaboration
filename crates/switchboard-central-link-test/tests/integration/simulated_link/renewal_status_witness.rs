//! A lossless record of every `LinkStatus` the link driver publishes.
//!
//! A receiver that a task polls sees only the latest value at that poll, so a
//! fault the driver publishes and then overwrites in the same turn never
//! reaches it. This witness is driven by the channel's own notification
//! instead: the sender wakes it inside `send`, after storing the new value and
//! before returning to the driver, and the wake polls the witness on the spot.
//! It therefore records each publication before the next one can replace it.
//! The test below holds the witness to that with a fault that is overwritten
//! before any task yields.

use std::{
    future::Future,
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Wake, Waker},
};

use switchboard_central_link::link_policy::LinkStatus;
use tokio::sync::watch;

type Recording = Pin<Box<dyn Future<Output = ()> + Send>>;

pub(super) struct StatusWitness {
    published: Arc<Mutex<Vec<LinkStatus>>>,
    recording: Mutex<Option<Recording>>,
    poll_requested: AtomicBool,
}

impl StatusWitness {
    /// Starts recording from the channel's current value. Attach it before
    /// the driver starts so its first publication is recorded too.
    pub(super) fn attach(status: &watch::Receiver<LinkStatus>) -> Arc<Self> {
        let mut watched = status.clone();
        let published = Arc::new(Mutex::new(vec![watched.borrow_and_update().clone()]));
        let recorded = published.clone();
        // Unconstrained: the wake runs inside the driver's poll, and a spent
        // cooperative budget there must not turn this poll into a deferral.
        let recording: Recording = Box::pin(tokio::task::unconstrained(async move {
            while watched.changed().await.is_ok() {
                let current = watched.borrow_and_update().clone();
                recorded.lock().unwrap().push(current);
            }
        }));
        let witness = Arc::new(Self {
            published,
            recording: Mutex::new(Some(recording)),
            poll_requested: AtomicBool::new(false),
        });
        witness.wake_by_ref();
        witness
    }

    /// Every value the channel held, in publication order.
    pub(super) fn published(&self) -> Vec<LinkStatus> {
        self.published.lock().unwrap().clone()
    }
}

impl Wake for StatusWitness {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.poll_requested.store(true, Ordering::SeqCst);
        // Whoever holds the recording re-checks the request after unlocking,
        // so a wake that finds it busy is never lost.
        while self.poll_requested.load(Ordering::SeqCst) {
            let Ok(mut recording) = self.recording.try_lock() else {
                return;
            };
            while self.poll_requested.swap(false, Ordering::SeqCst) {
                let Some(future) = recording.as_mut() else {
                    break;
                };
                let waker = Waker::from(self.clone());
                if future
                    .as_mut()
                    .poll(&mut Context::from_waker(&waker))
                    .is_ready()
                {
                    // The driver dropped its sender.
                    *recording = None;
                }
            }
        }
    }
}

#[tokio::test]
async fn the_witness_records_a_fault_the_driver_overwrites_before_any_task_yields() {
    let (status, watched) = watch::channel(LinkStatus::NotEnrolled);
    let mut sampler = watched.clone();
    let witness = StatusWitness::attach(&watched);
    let fault = LinkStatus::Fault {
        kind: central_link_client::LinkFault::LeaseSource,
    };

    // The driver's two publication paths, back to back with no await between.
    status.send_replace(fault.clone());
    status.send_if_modified(|current| {
        *current = LinkStatus::DiscoveryPending;
        true
    });
    // An unchanged value is not a publication.
    status.send_if_modified(|_| false);

    assert_eq!(
        *sampler.borrow_and_update(),
        LinkStatus::DiscoveryPending,
        "a sampling receiver sees only the overwrite"
    );
    assert_eq!(
        witness.published(),
        [LinkStatus::NotEnrolled, fault, LinkStatus::DiscoveryPending]
    );
    drop(status);
    assert!(witness.recording.lock().unwrap().is_none());
}
