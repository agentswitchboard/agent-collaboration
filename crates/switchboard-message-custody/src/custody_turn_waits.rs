//! The custody worker's waits on its in-flight lane calls and local deadlines.

use central_link_client::{
    CorrelatedReceiptResults, CorrelatedStatusReply, LinkLaneDisposition, WriteBatchDisposition,
};
use router_clock::{ClockInstant, RuntimeClock};
use std::{
    future::{Future, pending},
    pin::Pin,
};
use workspace_ids::RequestId;

use crate::{
    custody_link::outbox_driver::{OrphanProbe, PreparedWriteBatch},
    receipt_delivery::ReceiptFrame,
};

pub(crate) type InFlight<T> = Pin<Box<dyn Future<Output = T> + Send>>;
pub(crate) type WriteReply = (PreparedWriteBatch, WriteBatchDisposition);
pub(crate) type ReceiptReply = (ReceiptFrame, LinkLaneDisposition<CorrelatedReceiptResults>);
pub(crate) type OrphanReply = (OrphanProbe, LinkLaneDisposition<CorrelatedStatusReply>);

pub(crate) enum ReadyWriteTurn {
    Settled(Box<WriteReply>),
    Deadline,
}

pub(crate) async fn ready_write_turn(
    clock: &dyn RuntimeClock,
    deadline: Option<ClockInstant>,
    reply: &mut Option<InFlight<WriteReply>>,
) -> ReadyWriteTurn {
    // An already available disposition decides the member before a competing cutoff.
    tokio::select! {
        biased;
        outcome = poll_job(reply) => ReadyWriteTurn::Settled(Box::new(outcome)),
        () = sleep_until(clock, deadline) => ReadyWriteTurn::Deadline,
    }
}

pub(crate) struct OutstandingOrphan {
    pub(crate) request: RequestId,
    pub(crate) cutoff_reported: bool,
    pub(crate) completion: InFlight<OrphanReply>,
}

pub(crate) enum ReadyOrphanTurn {
    Answer(Box<OrphanReply>),
    Scan,
}

pub(crate) async fn ready_orphan_turn(
    clock: &dyn RuntimeClock,
    scan_at: Option<ClockInstant>,
    reply: &mut Option<OutstandingOrphan>,
) -> ReadyOrphanTurn {
    // The lane may already have accepted and published a reply while the
    // worker was held. Inspect it before an equally ready cutoff scan.
    tokio::select! {
        biased;
        result = async {
            match reply {
                Some(probe) => probe.completion.as_mut().await,
                None => pending().await,
            }
        } => ReadyOrphanTurn::Answer(Box::new(result)),
        () = sleep_until(clock, scan_at) => ReadyOrphanTurn::Scan,
    }
}

pub(crate) async fn poll_job<T>(job: &mut Option<InFlight<T>>) -> T {
    match job {
        Some(job) => job.await,
        None => pending().await,
    }
}

pub(crate) async fn sleep_until(clock: &dyn RuntimeClock, wake: Option<ClockInstant>) {
    match wake {
        Some(wake) => clock.sleep_until(wake).await,
        None => pending().await,
    }
}
