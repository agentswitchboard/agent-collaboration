#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
#![expect(
    clippy::panic,
    clippy::unwrap_used,
    reason = "A broken joined fixture must fail at its owning boundary."
)]

use router_clock::ClockNow as _;
use std::{os::unix::fs::PermissionsExt as _, pin::Pin, sync::Arc, time::Duration};

use central_link_client::WelcomeClockAnchor;
use central_link_protocol::ReceiptResult;
use collaboration_central_tokio::test_support::{MachineLinkFixture, start_session_link_fixture};
use collaboration_client::CollaborationClient;
use collaboration_mcp::test_support::ServedCollaborationApi;
use collaboration_service::{
    ApplicationFixture,
    collaboration_application::{
        message_operations::{MessageOperations, V0MessageAdmission},
        wake_operations::WakeOperations,
    },
};
use router_clock::{ClockInstant, ManualClock, RuntimeClock};
use runtime_primitives::{Clock, SyncTime};
use switchboard_central_link::DialAddress;
use switchboard_coordination_ports::wake_tools::{
    AdmittedLocalSession, OperationId, WakeAnswer, WakeDeliveryListArguments,
    WakeDeliveryShowArguments, WakeId, WakeOperationFuture, WakeSendArguments, WakeToolResult,
};
use switchboard_machine_core_store::{
    InboxDecision, InboxOfferExpiry, InboxStore, MACHINE_LOCAL_DATABASE, MachineLocalStore,
    WakeHandoff, WakeHandoffRow,
};
use switchboard_message_custody::{
    custody_task::CustodyTaskEvent,
    flush_clock::{FlushJitter, MachineFlushJitter, wake_for_mark},
    flush_marks::{FLUSH_JITTER_MILLIS, next_mark_after},
    receipt_delivery::ReceiptFrameOutcome,
    wake_handover::{
        WakeDeliveryFuture, WakeDeliveryPort, WakeDeliveryRequest, WakeHandoverOutcome,
    },
};
use switchboard_message_system::{
    CloseReport, MessageSystemStatus,
    test_support::{EnrolledFixtureMac, RunningFixtureMac},
    wake_tool_port::{
        LocalSessionCentralProof, LocalSessionProofProvider, UnregisteredSessionProofProvider,
        WakeCoordinator,
    },
};
use tokio::sync::{mpsc, oneshot, watch};
use workspace_ids::{MessageId, SessionId};
use workspace_model::{
    Timestamp,
    automation_timing::{ExpiryRule, TimingRule},
    central_mail::{MessageBody, MessageDelivery, MessageRecord},
    s4a_wake_wire::{OnExistingWake, WakeDeliveryView},
};

pub(super) use crate::joined_automation_sessions::Target;
use crate::joined_automation_sessions::{CallerSession, FixtureSessions, IssuedProof};

const CALLER: &str = "wake-author";
const RECIPIENT: &str = "wake-recipient";
const OTHER_RECIPIENT: &str = "wake-other-recipient";
const SESSIONS: FixtureSessions = FixtureSessions {
    callers: &[CALLER, RECIPIENT, OTHER_RECIPIENT],
    recipients: &[RECIPIENT, OTHER_RECIPIENT],
};

const INITIAL: &str = "2030-03-17T17:48:55Z";
pub(super) const TEXT: &str = concat!(
    "Inspect the build and read the full retained wake text. ",
    "This portion deliberately extends past the notice preview so the recipient can verify that the full message is still available."
);

pub(super) struct Arranged {
    pub(super) wake_id: WakeId,
    pub(super) operation_id: OperationId,
    pub(super) due: Timestamp,
}

pub(super) struct ObservedHandover {
    pub(super) request: WakeDeliveryRequest,
    pub(super) complete: oneshot::Sender<WakeHandoverOutcome>,
}

struct ObserveHandover(mpsc::UnboundedSender<ObservedHandover>);

impl WakeDeliveryPort for ObserveHandover {
    fn deliver_wake(&self, request: WakeDeliveryRequest) -> WakeDeliveryFuture<'_> {
        Box::pin(async move {
            let (complete, reply) = oneshot::channel();
            self.0.send(ObservedHandover { request, complete }).unwrap();
            Ok(reply.await.unwrap())
        })
    }
}

/// Reports which clock requests the component made while delegating time to the one ManualClock.
struct ObservedClock {
    clock: Arc<ManualClock>,
    wall: watch::Sender<Option<SyncTime>>,
    sleep: watch::Sender<Option<ClockInstant>>,
}

impl ObservedClock {
    fn new(clock: Arc<ManualClock>) -> Arc<Self> {
        Arc::new(Self {
            clock,
            wall: watch::channel(None).0,
            sleep: watch::channel(None).0,
        })
    }
}

impl Clock for ObservedClock {
    fn now(&self) -> SyncTime {
        self.clock.now()
    }
}

impl router_clock::ClockNow for ObservedClock {
    fn utc_now(&self) -> Timestamp {
        self.clock.utc_now()
    }

    fn monotonic_now(&self) -> ClockInstant {
        self.clock.monotonic_now()
    }
}

impl RuntimeClock for ObservedClock {
    fn wall_deadline(&self, deadline: SyncTime) -> ClockInstant {
        self.wall.send_replace(Some(deadline));
        self.clock.wall_deadline(deadline)
    }

    fn sleep_until(&self, deadline: ClockInstant) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        self.sleep.send_replace(Some(deadline));
        self.clock.sleep_until(deadline)
    }
}

/// Resolve each caller to the distinct proof issued by this Central instance.
struct WakeSessionProofs([IssuedProof; 2]);

impl LocalSessionProofProvider for WakeSessionProofs {
    fn proof_for<'call>(
        &'call self,
        caller: &'call AdmittedLocalSession,
    ) -> WakeOperationFuture<'call, Option<LocalSessionCentralProof>> {
        match self
            .0
            .iter()
            .find(|proof| &proof.caller == caller.address())
        {
            Some(proof) => proof.proof_for(caller),
            None => Box::pin(std::future::ready(Ok(None))),
        }
    }
}

pub(super) struct JoinedWakeStack {
    pub(super) clock: Arc<ManualClock>,
    pub(super) client: CollaborationClient,
    pub(super) caller: SessionId,
    pub(super) recipient: Target,
    pub(super) other_recipient: Target,
    pub(super) wait_polls: watch::Receiver<Option<ClockInstant>>,
    mac_marks: watch::Receiver<Option<SyncTime>>,
    central: MachineLinkFixture,
    mac: RunningFixtureMac,
    handovers: mpsc::UnboundedReceiver<ObservedHandover>,
    inbox: InboxStore,
    api: ServedCollaborationApi,
    _directory: tempfile::TempDir,
    anchor: WelcomeClockAnchor,
}

impl JoinedWakeStack {
    pub(super) async fn start(use_issued_proof: bool) -> Self {
        let clock = Arc::new(ManualClock::new(INITIAL.parse().unwrap()));
        let central = start_session_link_fixture(clock.clone()).await.unwrap();
        let enrolled = EnrolledFixtureMac::enroll(
            central.root_path(),
            RECIPIENT,
            clock.clone(),
            central.organization_id.as_str().parse().unwrap(),
            |machine| {
                let central = &central;
                async move {
                    let (enrollment, bearer) = central
                        .grant_machine(machine.as_str(), "019f0000-0000-7000-8000-000000005201")
                        .await
                        .unwrap();
                    central
                        .allow_session_workspace(machine.as_str())
                        .await
                        .unwrap();
                    (
                        enrollment.parse().unwrap(),
                        switchboard_machine_enrollment::SecretValue::new(bearer).unwrap(),
                    )
                }
            },
        )
        .await;
        let link = central
            .url(central.organization_id.as_str())
            .replacen("http://", "ws://", 1);
        let (offers, handovers) = mpsc::unbounded_channel();
        let port = Arc::new(ObserveHandover(offers));
        let machine = enrolled.address.machine_id.clone();
        let mac_clock = ObservedClock::new(clock.clone());
        let mac = enrolled
            .start_with_events(
                DialAddress::test_loopback(&link).unwrap(),
                mac_clock.clone(),
                Arc::new(SESSIONS),
                |events| {
                    events
                        .with_session_admission_approved(Arc::new(
                            switchboard_session_registration::SessionAdmissionPushWake::default(),
                        ))
                        .with_wake_delivery(move |enrolled_machine| {
                            assert_eq!(enrolled_machine, &machine);
                            port.clone()
                        })
                },
            )
            .await;
        let anchor = WelcomeClockAnchor {
            central_time: clock.utc_now(),
            observed_at: clock.monotonic_now(),
        };
        let caller = CallerSession::register(&central, &mac, &enrolled.address, CALLER).await;
        let recipient = CallerSession::register(&central, &mac, &enrolled.address, RECIPIENT)
            .await
            .target();
        let other =
            CallerSession::register(&central, &mac, &enrolled.address, OTHER_RECIPIENT).await;
        let other_recipient = Target {
            address: other.address.clone(),
            central_id: other.proof.central_session_id.clone(),
        };
        let caller_id = caller.address.session_id.clone();
        let proof: Arc<dyn LocalSessionProofProvider> = if use_issued_proof {
            Arc::new(WakeSessionProofs([
                IssuedProof {
                    caller: caller.address,
                    proof: caller.proof,
                },
                IssuedProof {
                    caller: other.address,
                    proof: other.proof,
                },
            ]))
        } else {
            Arc::new(UnregisteredSessionProofProvider)
        };
        let coordinator_clock = ObservedClock::new(clock.clone());
        let admission = Arc::new(V0MessageAdmission::new(
            enrolled.address.machine_id.clone(),
            Arc::new(SESSIONS),
        ));
        let message_ops = MessageOperations::new(
            admission.clone(),
            Arc::new(mac.front.clone()),
            clock.clone(),
        );
        let wake_ops = WakeOperations::new(
            admission,
            Arc::new(WakeCoordinator::new(
                mac.system.central_calls(),
                proof,
                coordinator_clock.clone(),
            )),
            clock.clone(),
        );
        let directory = tempfile::tempdir_in("/tmp").unwrap();
        std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let app = ApplicationFixture::new(
            "019f0000-0000-7000-8000-000000005202",
            "019f0000-0000-7000-8000-000000005203",
        )
        .unwrap()
        .build()
        .with_messages(message_ops)
        .with_wakes(wake_ops);
        let api = ServedCollaborationApi::start(directory.path(), app).unwrap();
        let client = CollaborationClient::connect_fixture(
            api.directory(),
            "joined-wake-stack",
            clock.clone(),
        )
        .await
        .unwrap();
        let inbox = InboxStore::new(
            MachineLocalStore::open(&enrolled.root().join(MACHINE_LOCAL_DATABASE))
                .await
                .unwrap(),
        );
        Self {
            clock,
            client,
            caller: caller_id,
            recipient,
            other_recipient,
            anchor,
            central,
            mac,
            handovers,
            inbox,
            api,
            wait_polls: coordinator_clock.sleep.subscribe(),
            mac_marks: mac_clock.wall.subscribe(),
            _directory: directory,
        }
    }

    pub(super) fn send_args(&self, target: &Target, mode: MessageDelivery) -> WakeSendArguments {
        let seconds = self.clock.utc_now().timestamp();
        let due = Timestamp::from_timestamp((seconds.div_euclid(300) + 1) * 300, 0).unwrap();
        WakeSendArguments {
            caller_session_id: Some(self.caller.clone()),
            operation_id: None,
            target: target.address.clone(),
            timing: TimingRule::At { at: due },
            expiry: ExpiryRule::None,
            text: TEXT.to_owned().try_into().unwrap(),
            delivery_mode: mode,
            generation_guard: Some(target.central_id.clone()),
            on_existing: OnExistingWake::Refuse,
        }
    }

    pub(super) async fn arrange(&self, target: &Target, mode: MessageDelivery) -> Arranged {
        let arguments = self.send_args(target, mode);
        let TimingRule::At { at } = &arguments.timing else {
            panic!("fixture sends at a grid mark");
        };
        let expected_due = *at;
        let result = self.client.wake_send(arguments).await.unwrap();
        let WakeToolResult::Returned(WakeAnswer::Created {
            wake_id,
            operation_id,
            next_due_at: due,
            delivery_mode,
            ..
        }) = result
        else {
            panic!("Central did not arrange the wake: {result:?}");
        };
        assert_eq!(due, expected_due);
        assert_eq!(delivery_mode, mode);
        Arranged {
            wake_id,
            operation_id,
            due,
        }
    }

    pub(super) async fn fire(&mut self, due: Timestamp) {
        let owner = self
            .central
            .host
            .central(&self.central.organization_id)
            .await
            .unwrap();
        let runtime = owner.runtime();
        assert_eq!(
            runtime.statement_host().published_alarm().unwrap(),
            Some(due)
        );
        let completed = runtime.alarm_completion_count();
        let failures = runtime.alarm_failures().len();
        let mut alarm = self.central.hold_next_alarm().await.unwrap();
        let mark = SyncTime::from_unix_millis(due.timestamp_millis());
        self.clock.advance_to(mark).unwrap();
        alarm.until_held().await;
        // Consume the empty Mac pass at the due mark before the Engine can offer mail.
        let following = next_mark_after(mark);
        drop(
            self.mac_marks
                .wait_for(|observed| *observed == Some(following))
                .await
                .unwrap(),
        );
        // Close the due mark's receipt window before any wake enters custody. The next
        // mark then witnesses Delivered while the test port still holds its answer.
        self.clock
            .advance_to(SyncTime::from_unix_millis(
                mark.unix_millis() + FLUSH_JITTER_MILLIS,
            ))
            .unwrap();
        alarm.release();
        tokio::select! {
            () = runtime.until_alarm_completed(completed + 1) => {}
            () = runtime.until_alarm_failed(failures + 1) => panic!("Central alarm failed: {:?}", runtime.alarm_failures()),
        }
    }

    pub(super) async fn observe_kept(&mut self, wake: &Arranged) {
        self.wait_for_row(&wake.wake_id, |row| row.handoff == WakeHandoff::Waiting)
            .await;
    }

    pub(super) fn drive_handover_mark(&self, due: Timestamp) -> SyncTime {
        let mark = next_mark_after(SyncTime::from_unix_millis(due.timestamp_millis()));
        let nominal = self.clock.wall_deadline(mark);
        self.advance_to(nominal.max(self.receipt_wake(mark)));
        mark
    }

    pub(super) async fn next_handover(&mut self) -> ObservedHandover {
        self.handovers.recv().await.unwrap()
    }

    pub(super) async fn observe_delivered(&mut self, request: &WakeDeliveryRequest) {
        self.wait_for_row(&request.wake_id, |row| {
            row.message_id == request.message_id && row.delivery_receipt_confirmed
        })
        .await;
    }

    pub(super) async fn observe_owed(
        &mut self,
        wake_id: &WakeId,
        message_id: &MessageId,
        expected: WakeHandoff,
    ) {
        self.wait_for_row(wake_id, |row| {
            &row.message_id == message_id && row.handoff == expected
        })
        .await;
    }

    pub(super) async fn confirm_final_receipts(&mut self, mark: SyncTime, count: usize) {
        self.advance_to(self.receipt_wake(next_mark_after(mark)));
        self.wait_receipts(count).await;
    }

    pub(super) async fn wait_receipts(&mut self, count: usize) {
        let mut recorded = 0;
        while recorded < count {
            match self.mac.events.recv().await.unwrap() {
                CustodyTaskEvent::Receipt(ReceiptFrameOutcome::Confirmed { results }) => {
                    assert!(
                        results
                            .iter()
                            .all(|result| *result == ReceiptResult::Recorded),
                        "{results:?}"
                    );
                    recorded += results.len();
                }
                CustodyTaskEvent::Failed(error) => panic!("custody failed: {error:?}"),
                CustodyTaskEvent::Receipt(ReceiptFrameOutcome::StaleCompletion) => {
                    panic!("receipt left its connection")
                }
                CustodyTaskEvent::Flush(_)
                | CustodyTaskEvent::Operator(_)
                | CustodyTaskEvent::Receipt(ReceiptFrameOutcome::RetryPending) => {}
            }
        }
        assert_eq!(recorded, count);
    }

    async fn wait_for_row(&mut self, wake_id: &WakeId, ready: impl Fn(&WakeHandoffRow) -> bool) {
        loop {
            let rows = self.inbox.scan_wake_handoffs().await.unwrap();
            assert!(rows.corrupt_rows.is_empty(), "{:?}", rows.corrupt_rows);
            for row in rows.healthy.iter().filter(|row| &row.wake_id == wake_id) {
                assert!(
                    !matches!(row.handoff, WakeHandoff::NotKnown { .. }),
                    "handover lost its outcome"
                );
                if ready(row) {
                    return;
                }
            }
            assert_eq!(
                self.mac.system.status().borrow().status,
                MessageSystemStatus::Connected
            );
            tokio::task::yield_now().await;
        }
    }

    fn receipt_wake(&self, mark: SyncTime) -> ClockInstant {
        let jitter = MachineFlushJitter::new(&self.recipient.address.machine_id);
        wake_for_mark(self.anchor, mark, jitter.jitter_millis(mark))
    }

    pub(super) fn advance_to(&self, deadline: ClockInstant) {
        self.clock
            .advance(deadline.saturating_duration_since(self.clock.monotonic_now()))
            .unwrap();
    }

    pub(super) async fn delivery(&self, wake_id: &WakeId) -> WakeDeliveryView {
        let result = self
            .client
            .wake_delivery_list(WakeDeliveryListArguments {
                caller_session_id: Some(self.caller.clone()),
                wake_id: wake_id.clone(),
                limit: Default::default(),
                after_delivery_id: None,
            })
            .await
            .unwrap();
        let WakeToolResult::Returned(WakeAnswer::DeliveriesListed { deliveries, .. }) = result
        else {
            panic!("Central did not list the wake deliveries: {result:?}");
        };
        let [delivery] = deliveries.as_slice() else {
            panic!("expected exactly one delivery: {deliveries:?}");
        };
        let result = self
            .client
            .wake_delivery_show(WakeDeliveryShowArguments {
                caller_session_id: Some(self.caller.clone()),
                delivery_id: delivery.delivery_id.clone(),
            })
            .await
            .unwrap();
        assert_eq!(
            result,
            WakeToolResult::Returned(WakeAnswer::DeliveryShown {
                delivery: delivery.clone()
            })
        );
        delivery.clone()
    }

    pub(super) async fn assert_no_wakes(&self) {
        let owner = self
            .central
            .host
            .central(&self.central.organization_id)
            .await
            .unwrap();
        let stored = owner
            .runtime()
            .statement_host()
            .read(central_storage::Statement {
                sql: "SELECT wake_id FROM automation_wakes",
                args: Vec::new(),
            })
            .await
            .unwrap();
        assert!(stored.rows.is_empty());
    }

    pub(super) async fn seed_newer_inbox_messages(&mut self, count: u16) {
        let arrived = self.clock.utc_now();
        let expiry = InboxOfferExpiry::DirectWithExpiry(arrived + Duration::from_secs(120));
        for index in 0..count {
            let filler = MessageRecord::queued_central(
                format!("019f0000-0000-7000-8000-00000000{index:04x}")
                    .parse()
                    .unwrap(),
                self.recipient.address.clone(),
                MessageBody::Direct {
                    body: "Newer inbox message".to_owned().try_into().unwrap(),
                    delivery: MessageDelivery::Auto,
                    reply_to: None,
                },
                arrived,
            );
            self.inbox
                .record_delivery(
                    &filler,
                    InboxDecision::Accepted,
                    arrived.timestamp_millis(),
                    expiry,
                )
                .await
                .unwrap();
        }
    }

    pub(super) async fn close(self) {
        self.api.stop().await.unwrap();
        assert_eq!(self.mac.system.close().await, CloseReport::Closed);
        self.central.close().await.unwrap();
    }
}
