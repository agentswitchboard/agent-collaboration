use std::{
    pin::pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

use central_link_client::ReadyLinkLane;
use central_link_protocol::{
    CorrelationId, DataFrame, FrameDirection, HandledMacCalls, LinkFrame, MacCall, MacCallKind,
    MacCallReply, MacCapabilities, TokenRenewalResult, TypedCallResult,
    approval_rpc::DeliverEndingReply, encode_text,
};
use futures_util::{FutureExt, SinkExt, StreamExt};
use router_clock::{ManualClock, RuntimeClock};
use serde_json::json;
use tokio::{
    io::DuplexStream,
    sync::{mpsc, oneshot, watch},
    task::JoinHandle,
};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{Message, protocol::Role},
};

use crate::{
    lease_source::{ApprovalServiceTarget, LeaseFailure, LeaseFuture, LeaseSource, LinkLease},
    link_driver::DriverSettings,
    link_lane::{LinkLaneHandle, link_lane_channel_with_handled_calls},
    link_policy::{LeaseVersion, LeaseWindow},
};

use super::super::super::control_write::{complete_registration, fresh_driver_with_lease};
use super::super::{
    BufferedFixture, Control, GatedSocket, HeartbeatFixture, SinkGate, SocketAttemptTiming,
    WriteCheckpoint, elapsed_tick, poll_driver, read_frame, send_welcome, start_attempt,
    test_settings,
};
use super::submit;

#[path = "mac_call_stop_renewal_test.rs"]
mod stop_at_renewal;

const DIGEST: &str =
    "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

fn handled_endings() -> HandledMacCalls {
    HandledMacCalls::try_from(vec![MacCallKind::DeliverEnding]).unwrap()
}

fn correlation(index: u32) -> CorrelationId {
    format!("019f0000-0000-7000-8000-{index:012x}")
        .parse()
        .unwrap()
}

struct GatedRenewalSource {
    requested: mpsc::UnboundedSender<LeaseVersion>,
    gate: Mutex<Option<oneshot::Receiver<()>>>,
}

impl LeaseSource<u8> for GatedRenewalSource {
    fn registration_target(&self, _binding: &u8) -> Result<ApprovalServiceTarget, LeaseFailure> {
        Ok(ApprovalServiceTarget {
            organization_id: "019f0000-0000-7000-8000-000000000001"
                .to_owned()
                .try_into()
                .map_err(|_| LeaseFailure::Fault)?,
        })
    }

    fn acquire<'source>(
        &'source self,
        binding: &'source u8,
        newer_than: Option<LeaseVersion>,
    ) -> LeaseFuture<'source, u8> {
        let gate = self.gate.lock().unwrap().take();
        Box::pin(async move {
            let prior = newer_than.unwrap();
            self.requested.send(prior).unwrap();
            if let Some(gate) = gate {
                let _ = gate.await;
            }
            Ok(LinkLease {
                window: LeaseWindow {
                    binding: *binding,
                    version: LeaseVersion(2),
                    usable_until: elapsed_tick(600),
                },
                token: "renewed.synthetic.credential"
                    .to_owned()
                    .try_into()
                    .unwrap(),
            })
        })
    }

    fn end(&self, _binding: &u8, _cause: central_link_client::EnrollmentEnd) {}
}

struct MacCallSocket {
    clock: Arc<ManualClock>,
    lane: LinkLaneHandle,
    peer: WebSocketStream<DuplexStream>,
    write_budget: Arc<AtomicUsize>,
    crossed: Arc<AtomicUsize>,
    write_polls: Arc<AtomicUsize>,
    transport_failed: Arc<AtomicBool>,
    gate: Arc<SinkGate>,
    turns: mpsc::UnboundedSender<oneshot::Sender<bool>>,
    shutdown: watch::Sender<bool>,
    _settings: watch::Sender<DriverSettings<u8>>,
    renewed_from: mpsc::UnboundedReceiver<LeaseVersion>,
    machine_id: String,
    task: JoinHandle<()>,
}

impl MacCallSocket {
    async fn start(lifetime_seconds: u64, lease_gate: Option<oneshot::Receiver<()>>) -> Self {
        let BufferedFixture {
            clock,
            boundary,
            socket,
            peer,
            remaining,
            crossed,
            write_polls,
            fail,
            ..
        } = BufferedFixture::new(4096).await;
        let fixture = HeartbeatFixture {
            clock: clock.clone(),
            ..HeartbeatFixture::new()
        };
        let machine_id = fixture.machine.as_str().to_owned();
        let mut peer = WebSocketStream::from_raw_socket(peer, Role::Server, None).await;
        send_welcome(&mut peer, &fixture, lifetime_seconds).await;

        let (lane, mut owner) = link_lane_channel_with_handled_calls(handled_endings());
        let calls = lane.central_calls();
        calls.attach_clock(clock.clone());
        let (turns, mut driver_turns) = mpsc::unbounded_channel::<oneshot::Sender<bool>>();
        let (shutdown, mut stopping) = watch::channel(false);
        let (settings, mut updates) = watch::channel(test_settings());
        let (renewals, renewed_from) = mpsc::unbounded_channel();
        let gate = Arc::new(SinkGate::default());
        let transport_gate = gate.clone();
        let task = tokio::spawn(async move {
            let mut socket = GatedSocket {
                socket,
                gate: transport_gate,
            };
            let renewal_source = GatedRenewalSource {
                requested: renewals,
                gate: Mutex::new(lease_gate),
            };
            let mut driver = fresh_driver_with_lease(&fixture, 1, &renewal_source);
            let attempt = start_attempt(&mut driver, 1);
            let mut control = Control {
                settings: &mut updates,
                shutdown: &mut stopping,
                observed: test_settings(),
            };
            let mut open = pin!(async {
                tokio::select! {
                    biased;
                    () = calls.watch_deadlines(fixture.clock.as_ref()) => {},
                    _ = driver.open_socket(
                        &mut socket,
                        &attempt,
                        &1,
                        SocketAttemptTiming {
                            started: elapsed_tick(0),
                            writes: &boundary,
                        },
                        &mut control,
                        &mut owner,
                    ) => {},
                }
            });
            while let Some(turn) = driver_turns.recv().await {
                let pending = open.as_mut().now_or_never().is_none();
                turn.send(pending).unwrap();
                if !pending {
                    break;
                }
            }
        });
        assert!(poll_driver(&turns).await);
        complete_registration(&mut peer).await;
        assert!(poll_driver(&turns).await);
        assert_eq!(
            read_frame(&mut peer).await,
            LinkFrame::Data(DataFrame::MacCapabilities(MacCapabilities {
                handled_calls: handled_endings(),
            }))
        );
        assert!(lane.watch_registered().borrow().is_some());
        crossed.store(0, Ordering::Relaxed);
        Self {
            clock,
            lane,
            peer,
            write_budget: remaining,
            crossed,
            write_polls,
            transport_failed: fail,
            gate,
            turns,
            shutdown,
            _settings: settings,
            renewed_from,
            machine_id,
            task,
        }
    }

    async fn send_frame(&mut self, frame: LinkFrame) {
        let text = encode_text(&frame, FrameDirection::ToRouter).unwrap();
        self.peer.send(Message::Text(text.into())).await.unwrap();
    }

    async fn send_deliver_ending(&mut self, corr: &CorrelationId) {
        let run = self
            .lane
            .watch_registered()
            .borrow()
            .as_ref()
            .unwrap()
            .router_run()
            .clone();
        let wire = json!({
            "kind": "callMac",
            "correlationId": corr,
            "request": {
                "call": "deliverEnding",
                "envelope": {
                    "target": {
                        "organizationId": "019f0000-0000-7000-8000-000000000001",
                        "machineId": self.machine_id,
                        "enrollmentId": "019f0000-0000-7000-8000-000000000003",
                        "routerRun": run.as_str(),
                    },
                    "body": {
                        "requestId": "019f0000-0000-7000-8000-000000000010",
                        "contentsDigest": DIGEST,
                        "ending": {"kind": "providerApproval", "ending": {"kind": "timedOut"}}
                    }
                }
            }
        })
        .to_string();
        self.peer.send(Message::Text(wire.into())).await.unwrap();
    }

    async fn heartbeat_after(&mut self, seconds: u64) {
        self.clock.advance(Duration::from_secs(seconds)).unwrap();
        assert!(poll_driver(&self.turns).await);
        assert_eq!(
            read_frame(&mut self.peer).now_or_never(),
            Some(LinkFrame::Ping)
        );
        self.send_frame(LinkFrame::Pong).await;
        assert!(poll_driver(&self.turns).await);
    }

    async fn stop(self) {
        drop(self.turns);
        self.task.await.unwrap();
    }
}

fn answer_ending(incoming: central_link_client::IncomingMacCall) {
    let MacCall::DeliverEnding(envelope) = *incoming.request else {
        panic!("expected DeliverEnding");
    };
    incoming
        .answer
        .answer(MacCallReply::deliver_ending(
            envelope.target,
            DeliverEndingReply::Received {},
        ))
        .unwrap();
}

#[tokio::test]
async fn ready_answer_near_renewal_waits_for_renewal_and_writes_after() {
    let mut fixture = MacCallSocket::start(120, None).await;
    fixture.heartbeat_after(20).await;
    fixture.heartbeat_after(20).await;
    fixture.clock.advance(Duration::from_secs(19)).unwrap();

    let corr = correlation(1);
    fixture.send_deliver_ending(&corr).await;
    assert!(poll_driver(&fixture.turns).await);
    let incoming = fixture.lane.mac_calls().try_next_call().unwrap();

    // 1 second before scheduled renewal (60s): 5s write window does not fit -> answer waits
    let polls_before = fixture.write_polls.load(Ordering::Relaxed);
    let crossed_before = fixture.crossed.load(Ordering::Relaxed);
    answer_ending(incoming);
    assert!(poll_driver(&fixture.turns).await);
    assert_eq!(fixture.write_polls.load(Ordering::Relaxed), polls_before);
    assert_eq!(fixture.crossed.load(Ordering::Relaxed), crossed_before);
    assert!(fixture.peer.next().now_or_never().is_none());

    // At 60s: Ping + RenewMachineToken are sent first, then the answer is written (even before renewal ACK!)
    fixture.clock.advance(Duration::from_secs(1)).unwrap();
    assert!(poll_driver(&fixture.turns).await);
    assert_eq!(fixture.renewed_from.try_recv().unwrap(), LeaseVersion(1));
    assert_eq!(
        read_frame(&mut fixture.peer).now_or_never(),
        Some(LinkFrame::Ping)
    );
    let Some(LinkFrame::Data(DataFrame::RenewMachineToken { correlation_id, .. })) =
        read_frame(&mut fixture.peer).now_or_never()
    else {
        panic!("renewal must precede the deferred Mac call answer");
    };
    // Answer fits in the remaining 60s of old authority, so it writes without waiting for renewal ACK
    assert!(matches!(
        read_frame(&mut fixture.peer).now_or_never(),
        Some(LinkFrame::Data(DataFrame::MacCallReply { correlation_id: actual, result }))
            if actual == corr && matches!(*result, TypedCallResult::Answered { .. })
    ));

    // Renewal ACK still completes before old authority ends
    fixture.send_frame(LinkFrame::Pong).await;
    let central_time = fixture.clock.utc_now();
    fixture
        .send_frame(LinkFrame::Data(DataFrame::MachineTokenRenewal {
            correlation_id,
            result: TokenRenewalResult::Renewed {
                central_time,
                effective_expires_at: central_time + Duration::from_secs(300),
            },
        }))
        .await;
    assert!(poll_driver(&fixture.turns).await);
    // Still alive past original 120s expiry
    for _ in 0..4 {
        fixture.heartbeat_after(20).await;
    }
    fixture.stop().await;
}

#[tokio::test]
async fn renewal_ack_is_read_after_at_most_one_mac_call_and_one_answer() {
    let mut fixture = MacCallSocket::start(120, None).await;
    fixture.heartbeat_after(20).await;
    fixture.heartbeat_after(20).await;

    // Receive four DeliverEnding calls before renewal and hold all four answers
    let mut held = Vec::new();
    for index in 1..=4u32 {
        fixture.send_deliver_ending(&correlation(index)).await;
        assert!(poll_driver(&fixture.turns).await);
        held.push(fixture.lane.mac_calls().try_next_call().unwrap());
    }

    // Trigger renewal at t=60s (old authority still live until t=120s)
    fixture.clock.advance(Duration::from_secs(20)).unwrap();
    assert!(poll_driver(&fixture.turns).await);
    assert_eq!(
        read_frame(&mut fixture.peer).now_or_never(),
        Some(LinkFrame::Ping)
    );
    let Some(LinkFrame::Data(DataFrame::RenewMachineToken { correlation_id, .. })) =
        read_frame(&mut fixture.peer).now_or_never()
    else {
        panic!("expected RenewMachineToken at t=60s");
    };
    fixture.send_frame(LinkFrame::Pong).await;
    assert!(poll_driver(&fixture.turns).await);

    // Queue the renewal ACK as the next readable frame, followed immediately by a peer Close.
    // Simultaneously make 1 outgoing work call AND 4 MacCallReply answers ready.
    // Because priority rotates (Call -> MacCallReply -> ReadFrame), the loop reads the
    // renewal ACK after at most 1 Mac call and 1 answer, then reads Close after at most 1 more
    // answer — never draining all 4 answers before reading the socket!
    let central_time = fixture.clock.utc_now();
    fixture
        .send_frame(LinkFrame::Data(DataFrame::MachineTokenRenewal {
            correlation_id,
            result: TokenRenewalResult::Renewed {
                central_time,
                effective_expires_at: central_time + Duration::from_secs(300),
            },
        }))
        .await;
    fixture.peer.send(Message::Close(None)).await.unwrap();
    let _work = submit(&fixture.lane, elapsed_tick(100));
    for call in held {
        answer_ending(call);
    }

    fixture.write_budget.store(8192, Ordering::Relaxed);
    let mut calls_seen = 0usize;
    let mut answers_seen = 0usize;
    let mut turns = 0usize;
    loop {
        let alive = poll_driver(&fixture.turns).await;
        while let Some(Some(Ok(Message::Text(text)))) = fixture.peer.next().now_or_never() {
            match central_link_protocol::decode_text(text.as_str(), FrameDirection::ToCentral)
                .unwrap()
            {
                LinkFrame::Data(DataFrame::CallCentral { .. }) => calls_seen += 1,
                LinkFrame::Data(DataFrame::MacCallReply { .. }) => answers_seen += 1,
                other => panic!("unexpected frame: {other:?}"),
            }
        }
        if !alive {
            break;
        }
        turns += 1;
        assert!(
            turns < 10,
            "peer Close after the renewal ACK must end the socket without starvation"
        );
    }
    assert!(
        calls_seen <= 1,
        "at most one Mac call may precede reading the renewal ACK, saw {calls_seen}"
    );
    assert!(
        answers_seen <= 2,
        "at most one answer before renewal ACK and one before Close may be written, saw {answers_seen}"
    );
    fixture.stop().await;
}

#[tokio::test]
async fn ready_answer_waits_for_held_lease_and_dropped_answer_closes_before_lease_resolves() {
    // Part 1: ready answer waits while lease is held back, then writes after lease resolves
    let (release_lease, lease_gate) = oneshot::channel();
    let mut fixture = MacCallSocket::start(120, Some(lease_gate)).await;
    fixture.heartbeat_after(20).await;
    fixture.heartbeat_after(20).await;

    let corr1 = correlation(10);
    fixture.send_deliver_ending(&corr1).await;
    assert!(poll_driver(&fixture.turns).await);
    let call1 = fixture.lane.mac_calls().try_next_call().unwrap();

    // Advance to t=60s: driver starts acquiring lease (held by lease_gate)
    fixture.clock.advance(Duration::from_secs(20)).unwrap();
    assert!(poll_driver(&fixture.turns).await);
    assert_eq!(
        read_frame(&mut fixture.peer).now_or_never(),
        Some(LinkFrame::Ping)
    );
    assert_eq!(fixture.renewed_from.try_recv().unwrap(), LeaseVersion(1));

    // Handler answers while lease is held -> answer is NOT written
    let polls_before = fixture.write_polls.load(Ordering::Relaxed);
    answer_ending(call1);
    assert!(poll_driver(&fixture.turns).await);
    assert_eq!(fixture.write_polls.load(Ordering::Relaxed), polls_before);
    assert!(fixture.peer.next().now_or_never().is_none());

    // Release lease -> renewal sent, then ready answer written
    release_lease.send(()).unwrap();
    assert!(poll_driver(&fixture.turns).await);
    assert!(matches!(
        read_frame(&mut fixture.peer).now_or_never(),
        Some(LinkFrame::Data(DataFrame::RenewMachineToken { .. }))
    ));
    assert!(matches!(
        read_frame(&mut fixture.peer).now_or_never(),
        Some(LinkFrame::Data(DataFrame::MacCallReply { correlation_id, .. })) if correlation_id == corr1
    ));
    fixture.stop().await;

    // Part 2: dropped answer closes IMMEDIATELY while lease is STILL held back, writing nothing
    let (_hold_lease_forever, lease_gate2) = oneshot::channel();
    let mut fixture2 = MacCallSocket::start(120, Some(lease_gate2)).await;
    fixture2.heartbeat_after(20).await;
    fixture2.heartbeat_after(20).await;

    let corr_a = correlation(20);
    let corr_b = correlation(21);
    fixture2.send_deliver_ending(&corr_a).await;
    assert!(poll_driver(&fixture2.turns).await);
    let call_a = fixture2.lane.mac_calls().try_next_call().unwrap();
    fixture2.send_deliver_ending(&corr_b).await;
    assert!(poll_driver(&fixture2.turns).await);
    let call_b = fixture2.lane.mac_calls().try_next_call().unwrap();

    // Advance to t=60s: lease acquisition is held open (write window closed)
    fixture2.clock.advance(Duration::from_secs(20)).unwrap();
    assert!(poll_driver(&fixture2.turns).await);
    assert_eq!(
        read_frame(&mut fixture2.peer).now_or_never(),
        Some(LinkFrame::Ping)
    );
    assert_eq!(fixture2.renewed_from.try_recv().unwrap(), LeaseVersion(1));

    // Answer A sits in ready_answers; then B drops its answer while lease is STILL held!
    answer_ending(call_a);
    assert!(poll_driver(&fixture2.turns).await);
    assert!(fixture2.peer.next().now_or_never().is_none());

    drop(call_b.answer);
    // Connection closes immediately (poll_driver returns false) and NO MacCallReply is written!
    let crossed_before_drop = fixture2.crossed.load(Ordering::Relaxed);
    assert!(
        !poll_driver(&fixture2.turns).await,
        "dropped answer must close the connection immediately even while lease is held"
    );
    assert_eq!(
        fixture2.crossed.load(Ordering::Relaxed),
        crossed_before_drop
    );
    assert!(matches!(
        fixture2.peer.next().now_or_never(),
        None | Some(None) | Some(Some(Err(_)))
    ));
    fixture2.stop().await;
}

#[tokio::test]
async fn an_answer_whose_write_the_stop_interrupts_before_its_first_byte_is_flushed_once() {
    // Arrange: a given answer's write waits on a sink that is not ready, before any byte.
    let mut fixture = MacCallSocket::start(120, None).await;
    let corr = correlation(40);
    fixture.send_deliver_ending(&corr).await;
    assert!(poll_driver(&fixture.turns).await);
    let call = fixture.lane.mac_calls().try_next_call().unwrap();
    fixture.gate.hold.set(WriteCheckpoint::Readiness).unwrap();
    answer_ending(call);
    assert!(poll_driver(&fixture.turns).await);
    assert!(fixture.gate.observed.load(Ordering::Relaxed));
    assert_eq!(fixture.crossed.load(Ordering::Relaxed), 0);
    assert!(fixture.peer.next().now_or_never().is_none());

    // Act: the stop interrupts that write; the sink is ready again for the stop's flush.
    fixture.gate.released.store(true, Ordering::Relaxed);
    fixture.shutdown.send_replace(true);
    assert!(
        !poll_driver(&fixture.turns).await,
        "the stop ends the socket"
    );

    // Assert: the answer reached the live link, exactly once, before the socket closed.
    let mut replies = Vec::new();
    while let Some(Some(Ok(Message::Text(text)))) = fixture.peer.next().now_or_never() {
        let frame =
            central_link_protocol::decode_text(text.as_str(), FrameDirection::ToCentral).unwrap();
        if matches!(frame, LinkFrame::Data(DataFrame::MacCallReply { .. })) {
            replies.push(frame);
        }
    }
    assert!(
        matches!(
            replies.as_slice(),
            [LinkFrame::Data(DataFrame::MacCallReply { correlation_id, result })]
                if *correlation_id == corr
                    && matches!(**result, TypedCallResult::Answered { .. })
        ),
        "{replies:?}"
    );
    fixture.stop().await;
}

#[tokio::test]
async fn unflushed_mac_call_reply_closes_connection_without_requeueing() {
    let mut fixture = MacCallSocket::start(120, None).await;
    let corr = correlation(30);
    fixture.send_deliver_ending(&corr).await;
    assert!(poll_driver(&fixture.turns).await);
    let call = fixture.lane.mac_calls().try_next_call().unwrap();

    // Hold flush with zero byte budget so the frame is staged unwritten, then fail transport -> DiscardUntouched
    fixture.write_budget.store(0, Ordering::Relaxed);
    answer_ending(call);
    assert!(poll_driver(&fixture.turns).await);
    assert_eq!(fixture.crossed.load(Ordering::Relaxed), 0);

    fixture.transport_failed.store(true, Ordering::Relaxed);
    assert!(
        !poll_driver(&fixture.turns).await,
        "an unflushed MacCallReply must close the connection"
    );
    assert_eq!(fixture.crossed.load(Ordering::Relaxed), 0);
    assert!(matches!(
        fixture.peer.next().now_or_never(),
        None | Some(None) | Some(Some(Err(_)))
    ));
    fixture.stop().await;
}
