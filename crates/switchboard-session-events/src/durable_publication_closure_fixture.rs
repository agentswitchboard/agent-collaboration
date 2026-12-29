//! Shared writer and publication gates for closure and replay tests.
use super::super::{baseline, fixed_v7, started};
use crate::{
    DurablePublicationOutcome, DurablePublisher, ProviderSessionEventHub, RecordingBudget,
    SessionLogWriter,
    owner_inbox::{HubPublicationFact, HubPublicationStamp, HubSessionInbox},
    session_log_key,
};
use message_board::SessionRef;
use router_clock::{ManualClock, RuntimeClock};
use std::num::NonZeroUsize;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};
use switchboard_session_log::{SessionLogFaultPoint, SessionLogKey, SessionLogStore};
use tokio_util::sync::CancellationToken;

type FaultGate = (std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>);

pub(in super::super) struct ClosureFixture {
    _root: tempfile::TempDir,
    pub(in super::super) clock: Arc<ManualClock>,
    pub(in super::super) scope_lookup:
        Arc<crate::registration_scope_test::GateableRegistrationScopeLookup>,
    pub(in super::super) hub: Arc<ProviderSessionEventHub>,
    pub(in super::super) session: SessionRef,
    pub(in super::super) inbox: HubSessionInbox,
    pub(in super::super) writer: Arc<SessionLogWriter>,
    pub(in super::super) publisher: DurablePublisher,
    pub(in super::super) key: SessionLogKey,
    pub(in super::super) incarnation: uuid::Uuid,
    pub(in super::super) group_begun_count: Arc<AtomicUsize>,
    pub(super) inbox_task: tokio::task::JoinHandle<()>,
    gate: Arc<Mutex<Option<FaultGate>>>,
    pub(super) stop: CancellationToken,
    writer_thread: Option<std::thread::JoinHandle<()>>,
}

impl ClosureFixture {
    pub(in super::super) async fn new(seed: u64) -> Self {
        Self::build(seed, false).await
    }

    pub(in super::super) async fn with_isolated_writer(seed: u64) -> Self {
        Self::build(seed, true).await
    }

    async fn build(seed: u64, isolate_writer: bool) -> Self {
        let root = tempfile::tempdir().expect("tempdir");

        let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
        let runtime_clock: Arc<dyn RuntimeClock> = Arc::clone(&clock) as Arc<dyn RuntimeClock>;
        let group_begun_count = Arc::new(AtomicUsize::new(0));
        let gate: Arc<Mutex<Option<FaultGate>>> = Arc::new(Mutex::new(None));
        let probe_count = Arc::clone(&group_begun_count);
        let probe_gate = Arc::clone(&gate);
        let log_store = SessionLogStore::open(
            &root
                .path()
                .join(switchboard_session_log::SESSION_LOG_FILE_NAME),
        )
        .await
        .expect("session log")
        .with_probe(Box::new(move |point| {
            if point == SessionLogFaultPoint::GroupBegun {
                probe_count.fetch_add(1, Ordering::SeqCst);
                let armed = probe_gate.lock().expect("gate").take();
                if let Some((entered, release)) = armed {
                    let _ = entered.send(());
                    let _ = release.recv();
                }
            }
        }));
        let (writer, writer_task) = SessionLogWriter::with_store(
            log_store,
            Arc::clone(&runtime_clock),
            RecordingBudget::default(),
        );
        writer.run_startup_recovery().await.expect("repair");
        let stop = CancellationToken::new();
        let writer_thread = if isolate_writer {
            let writer_stop = stop.clone();
            Some(std::thread::spawn(move || {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("writer runtime");
                rt.block_on(writer_task.run(writer_stop));
            }))
        } else {
            tokio::spawn(writer_task.run(stop.clone()));
            None
        };
        let scope_lookup =
            Arc::new(crate::registration_scope_test::GateableRegistrationScopeLookup::default());
        let hub = Arc::new(
            ProviderSessionEventHub::new(runtime_clock, scope_lookup.clone())
                .with_session_log(Arc::clone(&writer)),
        );
        let session: SessionRef = serde_json::from_value(serde_json::json!({
            "endpoint": {"serviceId": fixed_v7(seed), "endpointId": "claude-local"},
            "sessionId": fixed_v7(seed + 1),
        }))
        .expect("session");
        let (inbox, inbox_task) =
            hub.owner_inbox(session.clone(), NonZeroUsize::new(16).expect("cap"));
        let incarnation = fixed_v7(seed + 2);
        inbox.install_incarnation(None, incarnation).expect("owner");
        let inbox_task = tokio::spawn(inbox_task.expect("inbox").run(stop.clone()));
        let key = session_log_key(&session);
        let publisher = DurablePublisher::for_hub_session(&hub, &session, inbox.clone());
        Self {
            _root: root,
            clock,
            scope_lookup,
            hub,
            session,
            inbox,
            writer,
            publisher,
            key,
            incarnation,
            group_begun_count,
            inbox_task,
            gate,
            stop,
            writer_thread,
        }
    }

    pub(in super::super) fn stamp(&self, sequence: u64) -> HubPublicationStamp {
        HubPublicationStamp {
            incarnation: self.incarnation,
            sequence,
        }
    }

    pub(in super::super) async fn rebase_and_start(&self, turn: &str) {
        assert_eq!(
            self.publisher
                .publish_rebase(self.stamp(1), baseline())
                .await,
            DurablePublicationOutcome::Shown
        );
        self.commit_applied(2, vec![started(turn)]).await;
    }

    pub(in super::super) async fn commit_applied(&self, seq: u64, facts: Vec<HubPublicationFact>) {
        assert_eq!(
            self.publisher
                .publish_commit(self.stamp(seq), facts, 0)
                .await,
            DurablePublicationOutcome::Shown
        );
    }

    pub(in super::super) async fn assert_idle_no_open_parts(&self) {
        let cut = self
            .writer
            .capture_head_and_subscribe(&self.key)
            .await
            .expect("cut")
            .expect("history");
        assert!(cut.open_parts.is_empty(), "open parts must be empty");
        assert!(self.writer.is_idle(), "writer must return to idle");
    }

    pub(in super::super) fn arm_group_begun(
        &self,
    ) -> (std::sync::mpsc::Receiver<()>, std::sync::mpsc::Sender<()>) {
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        *self.gate.lock().expect("gate") = Some((entered_tx, release_rx));
        (entered_rx, release_tx)
    }

    pub(in super::super) async fn read_events(
        &self,
    ) -> Vec<switchboard_session_log::StoredSessionLogEvent> {
        let head = self
            .writer
            .head(&self.key)
            .await
            .expect("head")
            .expect("history");
        self.writer
            .events_after(&head.history_id, 0, 100)
            .await
            .expect("events")
    }
}

impl Drop for ClosureFixture {
    fn drop(&mut self) {
        *self
            .gate
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
        self.stop.cancel();
        if let Some(handle) = self.writer_thread.take() {
            let _ = handle.join();
        }
    }
}

pub(in super::super) async fn wait_gate(rx: std::sync::mpsc::Receiver<()>) {
    tokio::task::spawn_blocking(move || rx.recv())
        .await
        .expect("gate task")
        .expect("gate entered");
}
