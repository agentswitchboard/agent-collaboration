#![forbid(unsafe_code)]
//! Real-assembly proof for Step 2 (T-0295): through the shipping `HostPushDelivery`
//! (`notice_port` and `wake_port`), real `CredentialsStore`, real `NoticeCredentials`,
//! real `ExternalProviderSupervisor` (unloaded), real `CodexAppServerDeliveryRoute`,
//! real `ClaudeCodeSessionRegistry` with a live unreadable `{pid}.json` record, real
//! `CustodyLink` + `custody_task` (`HandoverRunner`), and real `RexFallbackNudgeWorker`
//! + `RexBindingRegistrar`:
//! - (a) Unloaded Antigravity and Cursor sessions get through (message notice -> `NotOpen`
//!   and custody enqueues `Direct` fallback, not `UnprovedRecipient`; wake -> `Wake` fallback).
//! - (b) An admitted interactive chat with a waiting Rex gets through (message notice ->
//!   `NoWayIn` and custody -> Rex delivers `RexNudgeKind::Inbox`; wake -> Rex delivers
//!   `RexNudgeKind::Inbox`).
//! - (c) A Claude session with the same unreadable live record is put off as today (message
//!   notice -> `UnprovedRecipient` with no fallback/Rex nudge; wake -> `Deferred` with no
//!   fallback/Rex nudge).

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use central_link_client::{
    AdmittedConnection, CorrelatedReceiptResults, CorrelatedRequestReply, CorrelatedStatusReply,
    ImmediateRequestCommand, LinkLaneDisposition, LinkLaneEvent, ReadyLinkLane,
    RegisteredConnection, RequestStatusCommand, SubmitReceiptsCommand, ValidatedDeliveryOffer,
    WriteBatchCommand, WriteBatchDisposition,
};
use central_link_protocol::{DeliveryMessage, DirectOfferBody, DirectOfferMessage, TimeLeft};
use claude_code_peer_messaging::{ClaudeCodePeerSocket, ClaudeCodeSessionRegistry};
use collaboration_central_conformance::session_link_scenarios::SESSION_WORKSPACE;
use collaboration_protocol::{EndpointId, EndpointRef, MachineLabel, UuidIdentity};
use collaboration_runtime::{
    CodexAppServerDeliveryRoute, EndpointDirectory, NativeControlBackend, NativeGenerationGate,
    UnmaterializedThreadHolder,
};
use router_clock::ClockNow as _;
use switchboard_credentials_store::{
    CredentialsStore, SessionCredentialWrite, StoredCredentialHarness,
};
use switchboard_machine_core_store::{InboxStore, MachineLocalOutbox, MachineLocalStore};
use switchboard_message_custody::{
    custody_link::CustodyLink,
    custody_task::{CustodyEventSink, CustodyTaskEvent, custody_task},
    fallback_nudge::{FallbackNudgePort, WaitingFallbackBatch, WaitingFallbackPayload},
    flush_clock::FlushJitter,
    handover_notice::{AdmittedEndpoint, HarnessKind, NoticeDeferred, NoticeFuture},
    outbox_work::OutboxWork,
    recipient_inbox::{InboxOfferResult, RecipientInbox},
    recipient_sessions::{RecipientSessionAnswer, RecipientSessionDirectory},
    wake_handover::{MessageDelivery, WakeDeliveryRequest, WakeHandoverOutcome},
};
use switchboard_rex_delivery::{
    binding_registry::RexBindingRegistry,
    domain::{RexFallbackConfig, RexInteractiveHarness, RexNudgeKind},
    registrar::{RexBindRequest, RexBindingRegistrar, RexServices},
    test_support::FakeRex,
    worker::RexFallbackNudgeWorker,
};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use workspace_ids::{ApprovalRequestId, MachineId, MessageId, SessionId, SessionRef};
use workspace_model::central_mail::{MessageSender, MessageState};

use super::{HostPushDelivery, HostTextRoutes};
use crate::{
    composite_wake_delivery::tests::unrestricted_directory,
    external_provider_supervisor::NoticeCredentials,
    push_delivery_test_support::{
        MACHINE, PeerRegistry, ScriptedProof, mail_target_for, manual_clock,
        supervisor_without_sessions,
    },
};

const SERVICE_ID: &str = "019f0000-0000-7000-8000-000000002950";
const ORG_ID: &str = "019f0000-0000-7000-8000-000000002951";
const ENROLLMENT_ID: &str = "019f0000-0000-7000-8000-000000002952";
const UNLOADED_AGY: &str = "019f0000-0000-7000-8000-00000000a001";
const UNLOADED_CURSOR: &str = "019f0000-0000-7000-8000-00000000a002";
const ADMITTED_CURSOR: &str = "019f0000-0000-7000-8000-00000000a003";
const CLAUDE_SESSION: &str = "019f0000-0000-7000-8000-00000000a004";

#[path = "../tests/support/codex_restart_delivery.rs"]
mod codex_restart_delivery;

struct IdleLinkLane {
    admitted: watch::Sender<Option<AdmittedConnection>>,
    registered: watch::Sender<Option<RegisteredConnection>>,
}

impl ReadyLinkLane for IdleLinkLane {
    fn watch_admitted(&self) -> watch::Receiver<Option<AdmittedConnection>> {
        self.admitted.subscribe()
    }
    fn watch_registered(&self) -> watch::Receiver<Option<RegisteredConnection>> {
        self.registered.subscribe()
    }
    fn submit_write_batch(
        &self,
        _: WriteBatchCommand,
    ) -> Pin<Box<dyn Future<Output = WriteBatchDisposition> + Send + '_>> {
        Box::pin(std::future::pending())
    }
    fn submit_receipts(
        &self,
        _: SubmitReceiptsCommand,
    ) -> Pin<Box<dyn Future<Output = LinkLaneDisposition<CorrelatedReceiptResults>> + Send + '_>>
    {
        Box::pin(std::future::pending())
    }
    fn request_status(
        &self,
        _: RequestStatusCommand,
    ) -> Pin<Box<dyn Future<Output = LinkLaneDisposition<CorrelatedStatusReply>> + Send + '_>> {
        Box::pin(std::future::pending())
    }
    fn submit_immediate_request(
        &self,
        _: ImmediateRequestCommand,
    ) -> Pin<Box<dyn Future<Output = LinkLaneDisposition<CorrelatedRequestReply>> + Send + '_>>
    {
        Box::pin(std::future::pending())
    }
    fn next_event(&self) -> Pin<Box<dyn Future<Output = Option<LinkLaneEvent>> + Send + '_>> {
        Box::pin(std::future::pending())
    }
}

struct ZeroJitter;
impl FlushJitter for ZeroJitter {
    fn jitter_millis(&self, _: runtime_primitives::SyncTime) -> i64 {
        0
    }
}

struct IgnoreCustodyEvents;
impl CustodyEventSink for IgnoreCustodyEvents {
    fn record_event(&self, _: CustodyTaskEvent) {}
}

struct AllKnownDirectory;
impl RecipientSessionDirectory for AllKnownDirectory {
    fn query_recipient_session<'a>(
        &'a self,
        _: &'a SessionId,
    ) -> Pin<Box<dyn Future<Output = RecipientSessionAnswer> + Send + 'a>> {
        Box::pin(std::future::ready(RecipientSessionAnswer::KnownOnce))
    }
}

struct FixedAdmittedEndpoints {
    admitted: SessionRef,
    harness: HarnessKind,
}

impl AdmittedEndpoint for FixedAdmittedEndpoints {
    fn endpoint<'a>(
        &'a self,
        target: &'a SessionRef,
    ) -> NoticeFuture<'a, Result<Option<HarnessKind>, ()>> {
        let answer = if target == &self.admitted {
            Ok(Some(self.harness.clone()))
        } else {
            Ok(None)
        };
        Box::pin(std::future::ready(answer))
    }
}

#[derive(Default)]
struct RecordingFallback {
    batches: Mutex<Vec<WaitingFallbackBatch>>,
    notify: tokio::sync::Notify,
}

impl RecordingFallback {
    fn snapshot(&self) -> Vec<WaitingFallbackBatch> {
        self.batches.lock().unwrap().clone()
    }
    fn drain(&self) -> Vec<WaitingFallbackBatch> {
        std::mem::take(&mut *self.batches.lock().unwrap())
    }
}

impl FallbackNudgePort for RecordingFallback {
    fn enqueue_waiting(&self, batch: WaitingFallbackBatch) {
        self.batches.lock().unwrap().push(batch);
        self.notify.notify_waiters();
    }
    fn notify_inbox_read(&self, _: &SessionRef, _: &[MessageId]) {}
    fn notify_approvals_observed(&self, _: &SessionRef, _: &[ApprovalRequestId]) {}
}

struct TeeFallback {
    recorded: Arc<RecordingFallback>,
    rex: Arc<dyn FallbackNudgePort>,
}

impl FallbackNudgePort for TeeFallback {
    fn enqueue_waiting(&self, batch: WaitingFallbackBatch) {
        self.recorded.enqueue_waiting(batch.clone());
        self.rex.enqueue_waiting(batch);
    }
    fn notify_inbox_read(&self, target: &SessionRef, ids: &[MessageId]) {
        self.recorded.notify_inbox_read(target, ids);
        self.rex.notify_inbox_read(target, ids);
    }
    fn notify_approvals_observed(&self, target: &SessionRef, ids: &[ApprovalRequestId]) {
        self.recorded.notify_approvals_observed(target, ids);
        self.rex.notify_approvals_observed(target, ids);
    }
}

fn direct_offer(target: &SessionRef, message_id: &str) -> ValidatedDeliveryOffer {
    let record = DirectOfferMessage {
        message_id: message_id.parse().unwrap(),
        sender: MessageSender::Central,
        target: target.clone(),
        body: DirectOfferBody::Direct {
            body: "direct notice under poisoned Claude peer"
                .to_owned()
                .try_into()
                .unwrap(),
            delivery: workspace_model::central_mail::MessageDelivery::Auto,
            reply_to: None,
        },
        state: MessageState::Queued,
        source: None,
    };
    ValidatedDeliveryOffer::new(
        Box::new(DeliveryMessage::Direct(record)),
        Some(TimeLeft::try_from(900_000_u32).unwrap()),
    )
    .unwrap()
}

fn wake_for(session: &str, message_id: &str, wake_id: &str) -> WakeDeliveryRequest {
    WakeDeliveryRequest {
        message_id: message_id.parse().unwrap(),
        wake_id: wake_id.parse().unwrap(),
        target: mail_target_for(MACHINE, session),
        text: "step 2 wake".to_owned().try_into().unwrap(),
        delivery: MessageDelivery::Auto,
        generation_guard: None,
    }
}

async fn wait_for_rex_nudges(fake: &FakeRex, expected: usize) {
    let notify = fake.sent_notify();
    loop {
        let notified = notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if fake.state().sent.len() >= expected {
            return;
        }
        notified.await;
    }
}

async fn wait_for_fallback_batches(recorded: &RecordingFallback, expected: usize) {
    loop {
        let notified = recorded.notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if recorded.snapshot().len() >= expected {
            return;
        }
        notified.await;
    }
}

#[tokio::test]
async fn unreadable_claude_peer_allows_unloaded_antigravity_cursor_and_admitted_rex_while_putting_off_claude()
 {
    let clock = manual_clock();
    let machine: MachineId = MACHINE.parse().unwrap();
    let root = tempfile::tempdir().unwrap();
    let credentials_store = Arc::new(tokio::sync::Mutex::new(
        CredentialsStore::open_in_directory_with_clock(root.path(), clock.as_ref())
            .await
            .unwrap(),
    ));
    let now_ms = clock.utc_now().timestamp_millis();
    let seeds = [
        (
            "019f0000-0000-7000-8000-00000000b001",
            StoredCredentialHarness::Antigravity,
            "antigravity-local",
            UNLOADED_AGY,
        ),
        (
            "019f0000-0000-7000-8000-00000000b002",
            StoredCredentialHarness::Cursor,
            "cursor-local",
            UNLOADED_CURSOR,
        ),
        (
            "019f0000-0000-7000-8000-00000000b003",
            StoredCredentialHarness::Cursor,
            "cursor-local",
            ADMITTED_CURSOR,
        ),
        (
            "019f0000-0000-7000-8000-00000000b004",
            StoredCredentialHarness::Claude,
            "claude-local",
            CLAUDE_SESSION,
        ),
    ];
    for (central, program, endpoint, session) in seeds {
        let write = SessionCredentialWrite::new(
            central.parse().unwrap(),
            machine.clone(),
            ORG_ID.to_owned(),
            ENROLLMENT_ID.to_owned(),
            SESSION_WORKSPACE.parse().unwrap(),
            program,
            SERVICE_ID.to_owned(),
            endpoint.to_owned(),
            session.parse().unwrap(),
            vec![0x33; 32],
        )
        .unwrap();
        credentials_store
            .lock()
            .await
            .save_session_credential(&write, now_ms)
            .await
            .unwrap();
    }
    let notice_credentials: NoticeCredentials = Arc::new(OnceLock::new());
    notice_credentials
        .set(credentials_store.clone())
        .ok()
        .unwrap();

    // Real shipping supervisor (no live loaded sessions), real Codex route (dead gate),
    // and real Claude registry containing one unreadable live `{pid}.json` record.
    let (_supervisor_dir, supervisor) = supervisor_without_sessions().await;
    let service_id = UuidIdentity::try_from(SERVICE_ID.to_owned()).unwrap();
    let codex_endpoint = EndpointRef {
        service_id: service_id.clone(),
        endpoint_id: EndpointId::try_from("codex-local".to_owned()).unwrap(),
    };
    let codex_route = Arc::new(CodexAppServerDeliveryRoute::new(
        service_id.clone(),
        EndpointDirectory::new(service_id),
        NativeControlBackend {
            endpoint: codex_endpoint.clone(),
            gate: NativeGenerationGate::default(),
            codex_home: root.path().join("codex"),
        },
        Arc::new(UnmaterializedThreadHolder::new()),
    ));
    let poisoned_claude = PeerRegistry::unreadable_live();

    // Real Rex fallback worker + registrar with FakeRex bound to the admitted Cursor chat.
    let fake_rex = Arc::new(FakeRex::default());
    {
        let mut state = fake_rex.state();
        state.name = "cursor".into();
        state.focused = false;
    }
    let rex_services = RexServices {
        nudge_enabled: true,
        registry: RexBindingRegistry::new(fake_rex.clone()),
        delivery: fake_rex.clone(),
        process: fake_rex.clone(),
        admission: fake_rex.clone(),
        open_chat: fake_rex.clone(),
        clock: clock.clone(),
    };
    let (rex_fallback, rex_worker) = RexFallbackNudgeWorker::new(
        rex_services.clone(),
        RexFallbackConfig {
            enabled: true,
            cooldown_secs: 0,
            skip_when_focused: false,
            focused_quiet_window_secs: 0,
            rex_binary_path: None,
        },
    );
    let rex_shutdown = CancellationToken::new();
    let rex_task = tokio::spawn(rex_worker.run(rex_shutdown.clone()));
    let admitted_target = mail_target_for(MACHINE, ADMITTED_CURSOR);
    RexBindingRegistrar {
        services: rex_services.clone(),
    }
    .bind(RexBindRequest {
        session: admitted_target.clone(),
        harness: RexInteractiveHarness::Cursor,
        server: "unix:///private/rex-step2.sock",
        block: "block:019f0000-0000-7000-8000-00000000d001",
        peer_uid: 501,
        peer_pid: 40,
    })
    .await
    .unwrap();

    let recorded_fallback = Arc::new(RecordingFallback::default());
    let push = HostPushDelivery {
        rex: Some(rex_services),
        credentials: notice_credentials,
        endpoints: Arc::new(FixedAdmittedEndpoints {
            admitted: admitted_target.clone(),
            harness: HarnessKind::Cursor,
        }),
        fallback: Some(Arc::new(TeeFallback {
            recorded: recorded_fallback.clone(),
            rex: rex_fallback,
        })),
        provider_supervisor: Some(supervisor),
        provider_store: None,
        ownership: None,
        routes: HostTextRoutes {
            codex_route,
            codex_endpoint,
            claude_peer_socket: Arc::new(ClaudeCodePeerSocket::new(
                poisoned_claude.root.path().to_owned(),
            )),
        },
        claude_sessions: Arc::new(ClaudeCodeSessionRegistry::new(
            poisoned_claude.root.path().to_owned(),
        )),
        machine_label: MachineLabel::try_from("Step2 Mac".to_owned()).unwrap(),
        proof_provider: Arc::new(ScriptedProof::None),
        directory: unrestricted_directory(),
        clock: clock.clone(),
        helper_turn_notifier: None,
    };
    let notice_port = push.notice_port(&machine);
    let wake_port = push.wake_port(&machine);

    // Seed waiting direct messages for all 4 sessions in real SQLite and drive real custody_task.
    let db_path = root.path().join("machine_local.sqlite");
    let mut seeder = RecipientInbox::new(
        InboxStore::new(MachineLocalStore::open(&db_path).await.unwrap()),
        machine.clone(),
        Arc::new(AllKnownDirectory),
        clock.clone(),
    );
    let agy_target = mail_target_for(MACHINE, UNLOADED_AGY);
    let cursor_target = mail_target_for(MACHINE, UNLOADED_CURSOR);
    let claude_target = mail_target_for(MACHINE, CLAUDE_SESSION);
    let agy_msg = "019f0000-0000-7000-8000-00000000e001";
    let cursor_msg = "019f0000-0000-7000-8000-00000000e002";
    let admitted_msg = "019f0000-0000-7000-8000-00000000e003";
    let claude_msg = "019f0000-0000-7000-8000-00000000e004";
    for (target, msg) in [
        (&agy_target, agy_msg),
        (&cursor_target, cursor_msg),
        (&admitted_target, admitted_msg),
        (&claude_target, claude_msg),
    ] {
        assert!(matches!(
            seeder
                .receive_offer(direct_offer(target, msg), clock.utc_now())
                .await
                .unwrap(),
            InboxOfferResult::Recorded { .. }
        ));
    }

    // Verify exact ready() deferrals before running the mark.
    for (target, expected) in [
        (&agy_target, NoticeDeferred::NotOpen),
        (&cursor_target, NoticeDeferred::NotOpen),
        (&admitted_target, NoticeDeferred::NoWayIn),
        (&claude_target, NoticeDeferred::UnprovedRecipient),
    ] {
        assert_eq!(
            notice_port.ready(target).await.err(),
            Some(expected),
            "{target:?}"
        );
    }

    let lane = Arc::new(IdleLinkLane {
        admitted: watch::channel(None).0,
        registered: watch::channel(None).0,
    });
    let outbox = OutboxWork::new(
        Box::new(MachineLocalOutbox::new(
            MachineLocalStore::open(&db_path).await.unwrap(),
        )),
        clock.clone(),
    );
    let inbox = RecipientInbox::new(
        InboxStore::new(MachineLocalStore::open(&db_path).await.unwrap()),
        machine.clone(),
        Arc::new(AllKnownDirectory),
        clock.clone(),
    );
    let custody = CustodyLink::new(lane, clock.clone(), Arc::new(ZeroJitter), outbox, inbox)
        .with_notice_port(notice_port);
    let (_calls, group) = custody_task(custody, Arc::new(IgnoreCustodyEvents));

    // Advance one minute mark: real HandoverRunner visits all 4 waiting recipients.
    clock.advance(Duration::from_secs(60)).unwrap();
    wait_for_fallback_batches(&recorded_fallback, 3).await;
    wait_for_rex_nudges(&fake_rex, 1).await;
    let notice_batches = recorded_fallback.drain();
    assert_eq!(notice_batches.len(), 3, "{notice_batches:?}");
    for (target, msg) in [
        (&agy_target, agy_msg),
        (&cursor_target, cursor_msg),
        (&admitted_target, admitted_msg),
    ] {
        assert!(
            notice_batches.contains(&WaitingFallbackBatch {
                target: target.clone(),
                payload: WaitingFallbackPayload::Direct {
                    message_ids: vec![msg.parse().unwrap()],
                },
            }),
            "missing direct fallback for {target:?} in {notice_batches:?}"
        );
    }
    assert!(
        !notice_batches.iter().any(|b| b.target == claude_target),
        "Claude session must stay put off under unreadable Claude record: {notice_batches:?}"
    );
    assert_eq!(fake_rex.state().sent.len(), 1);
    assert_eq!(fake_rex.state().sent[0].1, RexNudgeKind::Inbox);

    // Wakes through shipping HostPushDelivery::wake_port:
    // (a) unloaded Antigravity & Cursor reach fallback;
    // (b) admitted Cursor chat triggers a second real Rex nudge;
    // (c) Claude session stays put off with no fallback/Rex nudge.
    for (session, msg_id, wake_id, expect_fallback) in [
        (
            UNLOADED_AGY,
            "019f0000-0000-7000-8000-00000000e101",
            "019f0000-0000-7000-8000-00000000f101",
            true,
        ),
        (
            UNLOADED_CURSOR,
            "019f0000-0000-7000-8000-00000000e102",
            "019f0000-0000-7000-8000-00000000f102",
            true,
        ),
        (
            ADMITTED_CURSOR,
            "019f0000-0000-7000-8000-00000000e103",
            "019f0000-0000-7000-8000-00000000f103",
            true,
        ),
        (
            CLAUDE_SESSION,
            "019f0000-0000-7000-8000-00000000e104",
            "019f0000-0000-7000-8000-00000000f104",
            false,
        ),
    ] {
        assert_eq!(
            wake_port
                .deliver_wake(wake_for(session, msg_id, wake_id))
                .await,
            Ok(WakeHandoverOutcome::Deferred)
        );
        let batches = recorded_fallback.drain();
        if expect_fallback {
            assert_eq!(
                batches,
                vec![WaitingFallbackBatch {
                    target: mail_target_for(MACHINE, session),
                    payload: WaitingFallbackPayload::Wake {
                        message_ids: vec![msg_id.parse().unwrap()],
                    },
                }],
                "{session} wake must reach fallback despite unreadable Claude record"
            );
        } else {
            assert!(
                batches.is_empty(),
                "Claude wake must be put off without fallback under unreadable Claude record"
            );
        }
    }
    wait_for_rex_nudges(&fake_rex, 2).await;
    assert_eq!(fake_rex.state().sent.len(), 2);
    assert_eq!(fake_rex.state().sent[1].1, RexNudgeKind::Inbox);

    group.request_stop();
    group.join().await.unwrap();
    rex_shutdown.cancel();
    rex_task.await.unwrap();
}
