//! Repeated socket evictions while typed calls and queued deliveries are in
//! flight, and a seeded sweep of partition, hold, repair and eviction
//! schedules, between the real Mac link driver and custody and the real
//! Central over Turmoil TCP. Every backoff and re-Welcome runs on the one
//! injected clock.

use std::{collections::BTreeSet, time::Duration};

use central_link_client::{
    CorrelatedStatusReply, LinkLaneDisposition, ReadyLinkLane, RequestStatusCommand,
    UntouchedCommand,
};
use central_link_protocol::{
    CorrelationId, DataFrame, LinkFrame, ReceiptResult, RequestScope, RequestStatusAnswer,
    RequestStatusQuery,
};
use router_clock::{ClockInstant, RuntimeClock};
use switchboard_message_custody::{
    custody_status::CustodyRequestStatus,
    flush_clock::{shared_time_at, wake_for_mark},
    flush_marks::{FLUSH_JITTER_MILLIS, mark_in_window},
};
use tokio::task::JoinHandle;
use workspace_ids::MessageId;
use workspace_model::central_mail::MessageStatus;

#[path = "eviction_final_state.rs"]
mod final_state;

use final_state::{assert_one_receipt_confirmation, finish_and_assert_canonical_state};

use crate::simulated_link::{
    CENTRAL, MAC, SimulatedLink,
    custody_cases::{
        NetworkCustody, assert_one_offer_per_socket, offered_message, offers_for, queued_message,
        request_id,
    },
    fault_dice::FaultDice,
    packet_flight::{FrameKind, InFlightFrame, PacketFlight},
    run_link_case, run_seeded_central_case,
};

const SWEEP_SEEDS: u64 = 16;
/// A request id no case ever submits, for live status round trips.
const NEVER_SUBMITTED: u8 = 0x7e;
/// `NetworkCustody` sets the notice cadence under this request id before any
/// case runs, so Central answers its status with the recorded reply rather
/// than `NotFound`.
const CADENCE_REQUEST: u8 = 0;

fn correlation(round: u8) -> CorrelationId {
    format!("019f0000-0000-7000-8000-0000000000e{round:x}")
        .parse()
        .unwrap()
}

fn status_answer(frame: &InFlightFrame, correlation_id: &CorrelationId) -> RequestStatusAnswer {
    let LinkFrame::Data(DataFrame::RequestStatusReply {
        correlation_id: answered,
        result,
    }) = &frame.frame
    else {
        panic!("expected a status reply, got {:?}", frame.frame);
    };
    assert_eq!(answered, correlation_id);
    (**result).clone()
}

async fn status_command(
    case: &NetworkCustody,
    request: u8,
    correlation_id: CorrelationId,
) -> RequestStatusCommand {
    let proof = crate::registered_session_fixture::registered_fixture_session(
        &case.link.central,
        &case.session,
    )
    .await;
    RequestStatusCommand {
        session_proof: Some(proof),
        connection: case.link.admission.connection.clone(),
        send_before: case
            .link
            .clock
            .monotonic_now()
            .after(Duration::from_secs(5)),
        correlation_id,
        caller: case.caller(),
        query: RequestStatusQuery {
            request_id: request_id(request),
            scope: RequestScope::Organization,
        },
    }
}

async fn wait_registered(case: &NetworkCustody) {
    let connection = case.link.admission.connection.clone();
    drop(
        case.link
            .lane
            .watch_registered()
            .wait_for(|registered| {
                registered
                    .as_ref()
                    .is_some_and(|registered| registered.admitted().connection == connection)
            })
            .await
            .unwrap(),
    );
}

/// Evicts the live socket. Returns the frame index and instant it happened at.
async fn evict(case: &mut NetworkCustody) -> (usize, ClockInstant) {
    let after = case.link.network.frames().len();
    let evicted_at = case.link.clock.monotonic_now();
    case.link.reset_socket().await;
    (after, evicted_at)
}

/// The driver redials only once the injected clock reaches its backoff, and
/// the replacement is welcomed and registered at that same instant.
async fn rewelcome(
    case: &mut NetworkCustody,
    after: usize,
    evicted_at: ClockInstant,
) -> InFlightFrame {
    let retry = case.link.next_retry().await;
    assert!(
        retry > evicted_at,
        "the driver must back off before it redials"
    );
    assert!(
        case.link.dial_results.try_recv().is_err(),
        "the driver redialed before its backoff elapsed"
    );
    assert!(
        case.link
            .network
            .frames()
            .iter()
            .skip(after)
            .all(|frame| frame.kind != FrameKind::Welcome),
        "a Welcome crossed before the redial"
    );
    case.link.start_retry(retry);
    assert_eq!(case.link.dial_results.recv().await, Some(true));
    case.link.read_replacement().await;
    let welcome = case.link.network.seen(after, FrameKind::Welcome).await;
    assert_eq!(
        welcome.sent_at, retry,
        "the re-Welcome follows the injected clock"
    );
    wait_registered(case).await;
    welcome
}

fn spawn_status_call(
    case: &NetworkCustody,
    command: RequestStatusCommand,
) -> JoinHandle<LinkLaneDisposition<CorrelatedStatusReply>> {
    let lane = case.link.lane.clone();
    tokio::spawn(async move { lane.request_status(command).await })
}

/// A status call whose answer is in flight when the socket is evicted settles
/// once as lost; its correlation does not linger, and the stale answer that
/// arrives later reaches nobody: not even a replacement call that reuses its
/// correlation and is waiting for its own, different answer.
async fn evict_mid_status_call(case: &mut NetworkCustody, round: u8) {
    let correlation_id = correlation(round);
    let held_from = case.link.network.hold_next(FrameKind::StatusReply);
    let old_connection = case.link.admission.connection.clone();
    let call = spawn_status_call(
        case,
        status_command(case, NEVER_SUBMITTED, correlation_id.clone()).await,
    );
    let held = case
        .link
        .network
        .seen(held_from, FrameKind::StatusReply)
        .await;
    let stale_answer = status_answer(&held, &correlation_id);
    assert_eq!(stale_answer, RequestStatusAnswer::NotFound);
    let (after, evicted_at) = evict(case).await;
    let settled = call.await.unwrap();
    assert!(
        matches!(settled, LinkLaneDisposition::AnswerLost),
        "an evicted call settles once as lost: {settled:?}"
    );
    let mut stale = status_command(case, NEVER_SUBMITTED, correlation_id.clone()).await;
    stale.connection = old_connection;
    let fenced = case.link.lane.request_status(stale).await;
    assert!(
        matches!(
            fenced,
            LinkLaneDisposition::NotReached {
                cause: UntouchedCommand::ConnectionUnavailable
            }
        ),
        "the evicted connection must refuse new calls: {fenced:?}"
    );

    let welcome = rewelcome(case, after, evicted_at).await;
    assert_ne!(welcome.connection_port, held.connection_port);

    // The replacement call reuses the correlation and asks about a request
    // Central has answered, so its own answer cannot be mistaken for the
    // stale `NotFound`. The Mac's reader of the new socket is closed first,
    // so its answer stays whole in that socket however TCP cuts it,
    // independently of the stale reply held on the old one.
    case.link.read_probe.close_reads();
    let replacement = spawn_status_call(
        case,
        status_command(case, CADENCE_REQUEST, correlation_id.clone()).await,
    );
    let fresh_frame = case
        .link
        .network
        .seen_matching(
            after,
            |frame| {
                frame.kind == FrameKind::StatusReply
                    && frame.connection_port == welcome.connection_port
            },
            0,
        )
        .await;
    let fresh_answer = status_answer(&fresh_frame, &correlation_id);
    assert!(
        matches!(fresh_answer, RequestStatusAnswer::Answered(_)),
        "{fresh_answer:?}"
    );
    assert_ne!(fresh_answer, stale_answer);
    assert!(!replacement.is_finished(), "its answer is still held");

    // Release the stale reply while the replacement call waits.
    case.link.network.release_and_wait().await;
    for _ in 0..4 {
        case.link.network.step().await;
    }
    assert!(
        !replacement.is_finished(),
        "the stale reply settled the replacement call"
    );

    case.link.read_probe.open_reads();
    let fresh = replacement.await.unwrap();
    assert!(
        matches!(&fresh, LinkLaneDisposition::Answered {
            reply: CorrelatedStatusReply { correlation_id: answered, result }, ..
        } if answered == &correlation_id && **result == fresh_answer),
        "the replacement settles with its own answer: {fresh:?}"
    );
    assert_eq!(
        case.link
            .network
            .frames()
            .iter()
            .filter(|frame| frame.kind == FrameKind::StatusReply
                && frame.connection_port == welcome.connection_port)
            .count(),
        1,
        "exactly one status answer crossed the replacement"
    );
}

#[derive(Clone, Copy)]
enum OfferHold {
    Delivery,
    PrecedingReply,
}

/// A delivery offer in flight when the socket is evicted is offered once more
/// on the replacement, kept once, and confirmed once.
async fn evict_mid_offer(case: &mut NetworkCustody, round: u8, hold: OfferHold) -> MessageId {
    let receipt = case.enqueue(round).await;
    let held_from = case.link.network.hold_next(match hold {
        OfferHold::Delivery => FrameKind::Offer,
        OfferHold::PrecedingReply => FrameKind::WriteAnswer,
    });
    case.advance_to_next_mark().await;
    let held = case.link.network.seen(held_from, FrameKind::Offer).await;
    let message = offered_message(&held).clone();
    // A TCP hold on the offer can also withhold the preceding answer. Do
    // not wait for that answer before evicting the socket that carries it.
    let status = case.status(receipt.id.clone()).await;
    if matches!(hold, OfferHold::PrecedingReply) {
        assert_eq!(
            status,
            CustodyRequestStatus::Sent,
            "the held reply must not have settled the write"
        );
    }
    let already_settled = matches!(status, CustodyRequestStatus::Answered(_));
    if already_settled {
        assert_eq!(case.finish_write(&receipt).await, message);
    } else {
        // When the answer is also in flight, let this send window close
        // before cutting the link. The replacement then keeps the offer
        // before the next mark competes to send its receipt and write replay.
        let anchor = case.link.admission.clock_anchor;
        let shared = shared_time_at(anchor, case.link.clock.monotonic_now());
        if let Some(mark) = mark_in_window(shared) {
            let last_send = wake_for_mark(anchor, mark, FLUSH_JITTER_MILLIS - 1);
            case.advance_to(last_send.after(Duration::from_millis(1)));
        }
    }
    assert!(
        case.inbox
            .receipt_for(&message)
            .await
            .unwrap()
            .healthy
            .is_none()
    );

    let (after, evicted_at) = evict(case).await;
    let welcome = rewelcome(case, after, evicted_at).await;
    let fresh = case
        .link
        .network
        .seen_matching(
            after,
            |frame| {
                frame.kind == FrameKind::Offer && frame.connection_port == welcome.connection_port
            },
            0,
        )
        .await;
    assert_eq!(offered_message(&fresh), &message);
    case.wait_for_kept(&message).await;
    case.link.network.release_and_wait().await;
    // Settle the current receipt before advancing the clock for any write replay.
    confirm_kept_receipt(case, &message).await;
    if !already_settled {
        settle_offer_write_after_repair(case, &receipt, &message).await;
    }
    assert_one_offer_per_socket(case, &message);
    assert_eq!(offers_for(case, &message).len(), 2);
    message
}

async fn settle_offer_write_after_repair(
    case: &mut NetworkCustody,
    receipt: &switchboard_message_custody::custody_submission::OutboxReceipt,
    message: &MessageId,
) {
    // The replacement can replay within its open mark or leave the claim in
    // the outbox until the next one. A checked reply in flight needs no clock move.
    for _ in 0..2_000 {
        match case.status(receipt.id.clone()).await {
            CustodyRequestStatus::Sent => case.link.network.step().await,
            CustodyRequestStatus::InOutbox { .. } => {
                case.advance_to_next_mark().await;
                assert_eq!(&case.finish_write(receipt).await, message);
                return;
            }
            CustodyRequestStatus::Answered(_) => {
                assert_eq!(&case.finish_write(receipt).await, message);
                return;
            }
            status => {
                panic!("unexpected write status after repairing the offer socket: {status:?}")
            }
        }
    }
    panic!("offer write did not leave its in-flight state after repair");
}

/// A write whose answer is in flight when the socket is evicted is replayed
/// on the replacement and settles to the one message Central already queued.
async fn evict_mid_write(case: &mut NetworkCustody, round: u8) -> MessageId {
    let receipt = case.enqueue(round).await;
    let held_from = case.link.network.hold_next(FrameKind::WriteAnswer);
    case.advance_to_next_mark().await;
    case.link.network.seen(held_from, FrameKind::Batch).await;
    let stale = case
        .link
        .network
        .seen(held_from, FrameKind::WriteAnswer)
        .await;
    let canonical = queued_message(&stale);
    // Let the write's answer time out. The write may have left in the mark that was
    // still open, before the clock went on to the next one, so count from now.
    case.advance_to(case.link.clock.monotonic_now() + Duration::from_secs(7));

    let (after, evicted_at) = evict(case).await;
    case.wait_for_replay(&receipt.id).await;
    let welcome = rewelcome(case, after, evicted_at).await;
    let fresh = case
        .link
        .network
        .seen_matching(
            after,
            |frame| {
                frame.kind == FrameKind::Offer && frame.connection_port == welcome.connection_port
            },
            0,
        )
        .await;
    assert_eq!(offered_message(&fresh), &canonical);
    case.wait_for_kept(&canonical).await;
    case.link.network.release_and_wait().await;
    assert!(
        matches!(
            case.status(receipt.id.clone()).await,
            CustodyRequestStatus::InOutbox { .. }
        ),
        "the stale answer must not settle the replayed write"
    );
    case.advance_to_next_mark().await;
    let replay = case.link.network.seen(after, FrameKind::Batch).await;
    assert_eq!(replay.connection_port, welcome.connection_port);
    assert_eq!(case.finish_write(&receipt).await, canonical);
    confirm_kept_receipt(case, &canonical).await;
    assert_one_offer_per_socket(case, &canonical);
    canonical
}

/// A write submitted during a partition stays local, then settles once after
/// repair, on a replacement welcomed at the injected retry instant.
async fn partition_then_repair(case: &mut NetworkCustody, round: u8, seconds: u64) -> MessageId {
    let after = case.link.network.frames().len();
    // Off the whole-second retry grid, so no redial lands on the repair itself.
    let heal_at =
        case.link.clock.monotonic_now() + Duration::from_secs(seconds) + Duration::from_millis(500);
    turmoil::partition(MAC, CENTRAL);
    case.link.reset_socket().await;
    let receipt = case.enqueue(round).await;
    let mut retry = case.link.next_retry().await;
    while retry < heal_at {
        case.link.start_retry(retry);
        case.link.require_isolated_dial_failure().await;
        retry = case.link.next_retry().await;
    }
    case.advance_to(heal_at);
    assert!(matches!(
        case.status(receipt.id.clone()).await,
        CustodyRequestStatus::InOutbox { .. }
    ));
    assert!(
        case.link
            .network
            .frames()
            .iter()
            .skip(after)
            .all(|frame| !matches!(
                frame.kind,
                FrameKind::Welcome | FrameKind::Batch | FrameKind::Offer
            )),
        "nothing crosses an active partition"
    );
    turmoil::repair(MAC, CENTRAL);
    // PacketFlight needs to observe the new socket's individual frames.
    turmoil::hold(MAC, CENTRAL);
    case.link.start_retry(retry);
    assert_eq!(case.link.dial_results.recv().await, Some(true));
    case.link.read_replacement().await;
    let welcome = case.link.network.seen(after, FrameKind::Welcome).await;
    assert_eq!(welcome.sent_at, retry);
    wait_registered(case).await;
    case.advance_to_next_mark().await;
    let message = case.finish_write(&receipt).await;
    case.wait_for_kept(&message).await;
    confirm_kept_receipt(case, &message).await;
    message
}

/// The receipt for a kept message is confirmed exactly once, at whichever
/// mark custody sends it: a replacement admitted inside an open minute window
/// sends it at once.
async fn confirm_kept_receipt(case: &mut NetworkCustody, message: &MessageId) {
    if matches!(
        case.central_status(message).await,
        MessageStatus::Sent { .. }
    ) {
        case.advance_to_next_mark().await;
    }
    // Custody commits a confirmation and idles its receipt flight before it
    // reports `Confirmed`, and builds later receipt frames only from rows the
    // inbox still owes; `finish_and_assert_canonical_state` recounts at case end.
    case.wait_for_confirmation(&[ReceiptResult::Recorded]).await;
    assert_one_receipt_confirmation(&case.link.network, message);
    assert!(matches!(
        case.central_status(message).await,
        MessageStatus::Delivered { .. }
    ));
}

#[test]
fn repeated_evictions_mid_call_and_mid_offer_settle_every_call_once() {
    run_link_case(|link| async move {
        let mut case = NetworkCustody::start(link).await;
        let mut settled = Vec::new();
        for round in 1..=3 {
            evict_mid_status_call(&mut case, round).await;
            let message = evict_mid_offer(&mut case, round, OfferHold::Delivery).await;
            settled.push((request_id(round), message));
        }
        finish_and_assert_canonical_state(case, &settled).await;
    });
}

#[test]
fn an_offer_behind_a_held_write_reply_recovers_both_outcomes_once() {
    run_link_case(|link| async move {
        let mut case = NetworkCustody::start(link).await;
        let message = evict_mid_offer(&mut case, 1, OfferHold::PrecedingReply).await;
        finish_and_assert_canonical_state(case, &[(request_id(1), message)]).await;
    });
}

#[derive(Clone, Copy, Debug)]
enum LinkFault {
    EvictMidStatusCall,
    EvictMidWrite,
    EvictMidOffer,
    PartitionThenRepair { seconds: u64 },
}

impl LinkFault {
    const fn kind(self) -> &'static str {
        match self {
            Self::EvictMidStatusCall => "status call",
            Self::EvictMidWrite => "write",
            Self::EvictMidOffer => "offer",
            Self::PartitionThenRepair { .. } => "partition",
        }
    }
}

/// Two faults per seed, each drawn from the four kinds.
fn link_faults(seed: u64) -> [LinkFault; 2] {
    let mut dice = FaultDice::new(seed);
    let mut draw = || match dice.below(4) {
        0 => LinkFault::EvictMidStatusCall,
        1 => LinkFault::EvictMidWrite,
        2 => LinkFault::EvictMidOffer,
        _ => LinkFault::PartitionThenRepair {
            seconds: 10 + dice.below(61),
        },
    };
    [draw(), draw()]
}

#[test]
fn sixteen_seeded_partition_hold_and_eviction_schedules_converge_after_repair() {
    let mut kinds = BTreeSet::new();
    for seed in 0..SWEEP_SEEDS {
        let faults = link_faults(seed);
        kinds.extend(faults.iter().map(|fault| fault.kind()));
        run_seeded_central_case(
            seed,
            PacketFlight::new(),
            None,
            move |clock, network, fixture| async move {
                let link = SimulatedLink::start(clock, network, fixture).await;
                let mut case = NetworkCustody::start(link).await;
                let mut settled = Vec::new();
                for (round, fault) in (1..).zip(faults) {
                    let message = match fault {
                        LinkFault::EvictMidStatusCall => {
                            evict_mid_status_call(&mut case, round).await;
                            continue;
                        }
                        LinkFault::EvictMidWrite => evict_mid_write(&mut case, round).await,
                        LinkFault::EvictMidOffer => {
                            evict_mid_offer(&mut case, round, OfferHold::Delivery).await
                        }
                        LinkFault::PartitionThenRepair { seconds } => {
                            partition_then_repair(&mut case, round, seconds).await
                        }
                    };
                    settled.push((request_id(round), message));
                }
                finish_and_assert_canonical_state(case, &settled).await;
            },
        );
    }
    assert_eq!(
        kinds.len(),
        4,
        "the sweep must cover every fault kind: {kinds:?}"
    );
}
