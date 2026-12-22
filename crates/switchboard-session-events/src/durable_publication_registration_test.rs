//! D43: Central's registration, already in the provider store before a session's first lasting
//! save, is recorded on the log header in that save's own commit, whether or not the publisher
//! had found it before; and saves that look it up still reach the log in the owner's order.

use std::{
    num::NonZeroUsize,
    sync::{Arc, Mutex},
    time::Duration,
};

use router_clock::RuntimeClock;
use session_event_model::{SessionEvent, SessionState};
use sqlx::{Connection as _, sqlite::SqliteConnectOptions};
use switchboard_session_log::{
    SearchReadScope, SessionLogEventPayload, SessionLogFaultPoint, SessionLogStore,
};
use switchboard_session_payloads::{
    AssistantBody, BoundedText, FirstSeenAtMs, GroupPlace, Item, ItemBody, ItemOrder,
};
use switchboard_session_store::ProviderOperationStore;
use switchboard_session_store_contracts::{
    ProviderRegistrationAttachment, ProviderRegistrationLaunch, ProviderSessionBinding,
    ProviderSessionRecord,
};
use tokio_util::sync::CancellationToken;
use workspace_ids::WorkspaceId;

use super::super::{DurablePublicationOutcome, DurablePublisher, session_log_key};
use super::{baseline, ended, fixed_v7, started};
use crate::{
    NewTurnAdmission, ProviderSessionEventHub, RecordingBehindReason, RecordingBudget,
    SessionLogWriter, owner_inbox::HubPublicationFact, owner_inbox::HubPublicationStamp,
};

const REGISTERED_WORKSPACE: &str = "019abcde-f001-7a23-8b45-6789abcdef28";
const OTHER_WORKSPACE: &str = "019abcde-f001-7a23-8b45-6789abcdef31";
// Fixed UUIDv7s: the store row and the hub session must name the very same session.
const SERVICE_ID: &str = "019abcde-f001-7a23-8b45-6789abcdef24";
const SESSION_ID: &str = "019abcde-f001-7a23-8b45-6789abcdef32";

type CommitGate = (std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>);

fn session_json() -> serde_json::Value {
    serde_json::json!({
        "endpoint": {"serviceId": SERVICE_ID, "endpointId": "claude-local"},
        "sessionId": SESSION_ID,
    })
}

/// Records the session's launch and Central's registration in the provider store, as the
/// Host does when Central registers a session.
async fn register(store: &mut ProviderOperationStore, root: &std::path::Path) {
    let target: collaboration_protocol::SessionRef =
        serde_json::from_value(session_json()).expect("stored target");
    let owner: collaboration_protocol::ProviderIdentity =
        serde_json::from_value(serde_json::json!({"humanId":"owner"})).expect("owner");
    let attachment: ProviderRegistrationAttachment = serde_json::from_value(serde_json::json!({
        "machine_id":"019abcde-f001-7a23-8b45-6789abcdef25",
        "organization_id":"019abcde-f001-7a23-8b45-6789abcdef26",
        "enrollment_id":"019abcde-f001-7a23-8b45-6789abcdef27",
        "workspace_id": REGISTERED_WORKSPACE
    }))
    .expect("attachment");
    let launch: ProviderRegistrationLaunch = serde_json::from_value(serde_json::json!({
        "agent_program":"claude", "session_kind":{"kind":"ordinary"},
        "creator":{"kind":"router_operator"}
    }))
    .expect("launch");
    let record = ProviderSessionRecord {
        antigravity_account_id: None,
        target,
        working_directory: root.display().to_string().try_into().expect("cwd"),
        requested_policy: collaboration_protocol::ProviderRequestedPolicy {
            access: collaboration_protocol::RouterAccess::WriteRestricted,
        },
        created_by: owner.clone(),
        approver: owner,
        updated_at_ms: 10,
        resume: Default::default(),
    };
    store
        .record_provider_launch(&record, &attachment, &launch)
        .await
        .expect("launch");
    let binding = ProviderSessionBinding::new(
        "019abcde-f001-7a23-8b45-6789abcdef29"
            .parse()
            .expect("Central id"),
    );
    store
        .save_provider_registration(&record.target, &attachment, &binding, 11)
        .await
        .expect("registered row");
}

fn reply(turn: &str, text: &str) -> Item {
    Item {
        id: "reply".parse().expect("item id"),
        turn: Some(turn.parse().expect("turn id")),
        order: ItemOrder::from(1),
        first_seen_at_ms: FirstSeenAtMs::try_from(1_000).expect("first seen"),
        body: ItemBody::Assistant {
            group: GroupPlace {
                id: "group-1".parse().expect("group id"),
                order: ItemOrder::from(1),
            },
            body: AssistantBody::Message {
                text: BoundedText::whole(text),
            },
        },
    }
}

/// The header's workspace and the number of saved events, read through a separate read-only
/// open of the log file.
async fn header_and_events(path: &std::path::Path, key: &str) -> (Option<String>, i64) {
    let mut reader = sqlx::SqliteConnection::connect_with(
        &SqliteConnectOptions::new().filename(path).read_only(true),
    )
    .await
    .expect("a read-only reader");
    let workspace: Option<Option<String>> =
        sqlx::query_scalar("SELECT workspace_id FROM session_headers WHERE session_key = ?")
            .bind(key)
            .fetch_optional(&mut reader)
            .await
            .expect("the header");
    let events: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM session_events")
        .fetch_one(&mut reader)
        .await
        .expect("the events");
    (workspace.flatten(), events)
}

/// Saves a searchable reply in `turn` through `writer`, then counts the hits for its words
/// from the registered workspace and from another one, through a separate open of the log.
async fn scoped_hits(
    writer: &SessionLogWriter,
    path: &std::path::Path,
    turn: &str,
) -> (usize, usize) {
    let key = session_log_key(&serde_json::from_value(session_json()).expect("session"));
    for payload in [
        SessionLogEventPayload::ItemOpened {
            item: reply(turn, ""),
        },
        SessionLogEventPayload::ItemFinished {
            item: reply(turn, "registered workspace words"),
        },
    ] {
        writer
            .commit_events(key.clone(), None, vec![writer.new_event(payload)])
            .await
            .expect("saved");
    }
    let mut searcher = SessionLogStore::open(path).await.expect("a separate open");
    let mut counts = Vec::new();
    for workspace in [REGISTERED_WORKSPACE, OTHER_WORKSPACE] {
        let scope = SearchReadScope::Workspaces(vec![
            WorkspaceId::try_from(workspace.to_owned()).expect("workspace"),
        ]);
        counts.push(
            searcher
                .search("registered", &scope, 10)
                .await
                .expect("search")
                .len(),
        );
    }
    (counts[0], counts[1])
}

/// A real provider store, session log (held just after the first commit following arming),
/// hub, owner inbox and publisher for one session.
struct Fixture {
    root: tempfile::TempDir,
    path: std::path::PathBuf,
    hub: Arc<ProviderSessionEventHub>,
    writer: Arc<SessionLogWriter>,
    writer_task: tokio::task::JoinHandle<()>,
    publisher: DurablePublisher,
    incarnation: uuid::Uuid,
    gate: Arc<Mutex<Option<CommitGate>>>,
    stop: CancellationToken,
    /// The one injected clock.
    clock: Arc<router_clock::ManualClock>,
    /// The hub's provider store; holding its lock holds every registration lookup.
    provider_store: Arc<tokio::sync::Mutex<ProviderOperationStore>>,
}

impl Fixture {
    async fn new(registered: bool) -> Self {
        let root = tempfile::tempdir().expect("temporary root");
        let path = root
            .path()
            .join(switchboard_session_log::SESSION_LOG_FILE_NAME);
        let mut provider_store =
            ProviderOperationStore::open(&root.path().join("operations.sqlite"))
                .await
                .expect("operations store");
        if registered {
            register(&mut provider_store, root.path()).await;
        }
        let manual_clock = Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH));
        let clock: Arc<dyn RuntimeClock> = manual_clock.clone();
        let provider_store = Arc::new(tokio::sync::Mutex::new(provider_store));
        let gate: Arc<Mutex<Option<CommitGate>>> = Arc::default();
        let probe_gate = Arc::clone(&gate);
        let log_store = SessionLogStore::open(&path)
            .await
            .expect("session log")
            .with_probe(Box::new(move |point| {
                if point == SessionLogFaultPoint::AfterCommit
                    && let Some((entered, release)) = probe_gate.lock().expect("gate").take()
                {
                    let _sent = entered.send(());
                    let _released = release.recv();
                }
            }));
        let (writer, writer_task) =
            SessionLogWriter::with_store(log_store, Arc::clone(&clock), RecordingBudget::default());
        writer.run_startup_recovery().await.expect("startup repair");
        let stop = CancellationToken::new();
        let writer_task = tokio::spawn(writer_task.run(stop.clone()));
        let hub = Arc::new(
            ProviderSessionEventHub::new(Arc::clone(&provider_store), clock)
                .with_session_log(Arc::clone(&writer)),
        );
        let session: message_board::SessionRef =
            serde_json::from_value(session_json()).expect("session");
        let (inbox, inbox_task) =
            hub.owner_inbox(session.clone(), NonZeroUsize::new(8).expect("capacity"));
        let incarnation = fixed_v7(3);
        inbox
            .install_incarnation(None, incarnation)
            .expect("install owner");
        tokio::spawn(inbox_task.expect("inbox worker").run(stop.clone()));
        let publisher = DurablePublisher::for_hub_session(&hub, &session, inbox);
        Self {
            root,
            path,
            hub,
            writer,
            writer_task,
            publisher,
            incarnation,
            gate,
            stop,
            clock: manual_clock,
            provider_store,
        }
    }

    /// The writer's verdict for this session's next turn, and whether it has no work at all.
    fn recording(&self) -> (NewTurnAdmission, bool) {
        (
            self.writer.admit_new_turn(self.publisher.session_key()),
            self.writer.is_idle(),
        )
    }

    fn stamp(&self, sequence: u64) -> HubPublicationStamp {
        HubPublicationStamp {
            incarnation: self.incarnation,
            sequence,
        }
    }

    fn key(&self) -> String {
        self.publisher.session_key().as_str().to_owned()
    }

    async fn known_to_the_hub(&self) -> Option<String> {
        let session = serde_json::from_value(session_json()).expect("session");
        self.hub
            .registered_workspace(&session)
            .await
            .map(|(_central_id, workspace)| workspace.to_string())
    }

    /// Arms the gate: the next commit holds the writer just after it until released.
    fn hold_next_commit(&self) -> (std::sync::mpsc::Receiver<()>, std::sync::mpsc::Sender<()>) {
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        *self.gate.lock().expect("gate") = Some((entered_tx, release_rx));
        (entered_rx, release_tx)
    }
}

async fn until_entered(entered: std::sync::mpsc::Receiver<()>) {
    tokio::task::spawn_blocking(move || entered.recv())
        .await
        .expect("join")
        .expect("the save committed");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_registration_known_before_the_first_save_is_bound_in_that_saves_own_commit() {
    let fixture = Fixture::new(true).await;
    let key = fixture.key();
    let known_to_the_hub = fixture.known_to_the_hub().await;

    // A batch that saves nothing reaches its readers, then finds Central's registration; the
    // session has no log yet, so there is no header to bind.
    fixture
        .publisher
        .publish_rebase(fixture.stamp(1), baseline())
        .await;
    let settings_only = fixture
        .publisher
        .publish_commit(
            fixture.stamp(2),
            vec![HubPublicationFact::Event(SessionEvent::StateChanged {
                state: SessionState::Idle,
            })],
            0,
        )
        .await;
    let before_first_save = header_and_events(&fixture.path, &key).await;
    // The first lasting save: held just after its commit, before anything else can run.
    let (entered, release) = fixture.hold_next_commit();
    let first_save = tokio::spawn(fixture.publisher.publish_commit(
        fixture.stamp(3),
        vec![started("turn-1")],
        0,
    ));
    until_entered(entered).await;
    let at_its_commit = header_and_events(&fixture.path, &key).await;
    release.send(()).expect("release the writer");
    let first_saved = first_save.await.expect("first save");
    let hits = scoped_hits(&fixture.writer, &fixture.path, "turn-1").await;

    assert_eq!(
        known_to_the_hub.as_deref(),
        Some(REGISTERED_WORKSPACE),
        "Central's registration is in the provider store before any save"
    );
    assert_eq!(settings_only, DurablePublicationOutcome::Applied);
    assert_eq!(
        before_first_save,
        (None, 0),
        "no header existed before the first save, so no earlier bind could change one"
    );
    assert_eq!(
        at_its_commit,
        (Some(REGISTERED_WORKSPACE.to_owned()), 1),
        "the first save's own commit holds both its event and the header's workspace"
    );
    assert_eq!(first_saved, DurablePublicationOutcome::Applied);
    assert_eq!(
        hits,
        (1, 0),
        "the registered workspace finds the session's words and another workspace does not"
    );
    fixture.stop.cancel();
}

/// Round 7 P1: a fresh publisher has found nothing yet, and the session's very first batch
/// saves lasting facts. That save looks the registration up itself, so a crash straight after
/// its commit, before any later lookup could run, still leaves the header bound.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fresh_publishers_first_lasting_save_binds_a_registration_already_on_disk() {
    let fixture = Fixture::new(true).await;
    let key = fixture.key();
    let known_to_the_hub = fixture.known_to_the_hub().await;

    // No rebase and no earlier batch: the publisher's very first batch is lasting.
    let (entered, release) = fixture.hold_next_commit();
    let first_save = tokio::spawn(fixture.publisher.publish_commit(
        fixture.stamp(1),
        vec![started("turn-1")],
        0,
    ));
    until_entered(entered).await;
    let at_its_commit = header_and_events(&fixture.path, &key).await;
    // The crash: the publication dies before its reply and its fallback, and the writer stops.
    first_save.abort();
    release.send(()).expect("release the writer");
    fixture.stop.cancel();
    let Fixture {
        root,
        path,
        hub,
        writer,
        writer_task,
        publisher,
        ..
    } = fixture;
    writer_task.await.expect("writer stopped");
    drop((publisher, hub, writer));
    // A new process: the log reopened, its startup repair run, and nothing else.
    let clock: Arc<dyn RuntimeClock> =
        Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let (reopened, reopened_task) =
        SessionLogWriter::open(&path, clock, RecordingBudget::default())
            .await
            .expect("reopened log");
    let repair = reopened
        .run_startup_recovery()
        .await
        .expect("startup repair");
    let after_reopen = header_and_events(&path, &key).await;
    let stop = CancellationToken::new();
    tokio::spawn(reopened_task.run(stop.clone()));
    reopened
        .commit_events(
            switchboard_session_log::SessionLogKey::new(key.clone()),
            None,
            vec![reopened.new_event(SessionLogEventPayload::TurnStarted {
                turn_id: "turn-2".parse().expect("turn id"),
            })],
        )
        .await
        .expect("a later turn saved");
    let hits = scoped_hits(&reopened, &path, "turn-2").await;

    assert_eq!(known_to_the_hub.as_deref(), Some(REGISTERED_WORKSPACE));
    assert_eq!(
        at_its_commit,
        (Some(REGISTERED_WORKSPACE.to_owned()), 1),
        "the first save's own commit holds both its event and the header's workspace"
    );
    assert_eq!(repair.turns, 1, "the interrupted turn was repaired");
    assert_eq!(
        after_reopen,
        (Some(REGISTERED_WORKSPACE.to_owned()), 2),
        "the workspace survives the crash and the reopen with no owner activity"
    );
    assert_eq!(
        hits,
        (1, 0),
        "the registered workspace finds the session's words and another workspace does not"
    );
    stop.cancel();
    drop(root);
}

/// Saves that must look the registration up first still reach the log in the owner's order,
/// even when the later batch's future is polled first.
#[tokio::test]
async fn saves_that_look_the_registration_up_first_keep_the_owners_order() {
    let fixture = Fixture::new(false).await;
    fixture
        .publisher
        .publish_rebase(fixture.stamp(1), baseline())
        .await;
    let start = fixture
        .publisher
        .publish_commit(fixture.stamp(2), vec![started("turn-1")], 0);
    let end = fixture
        .publisher
        .publish_commit(fixture.stamp(3), vec![ended("turn-1")], 0);

    let (ended_outcome, started_outcome) = tokio::join!(end, start);
    let saved: Vec<u64> = fixture
        .hub
        .durable_events(&serde_json::from_value(session_json()).expect("session"))
        .await
        .iter()
        .map(|event| event.event_number)
        .collect();

    assert_eq!(started_outcome, DurablePublicationOutcome::Applied);
    assert_eq!(
        ended_outcome,
        DurablePublicationOutcome::Applied,
        "the end was saved after its start, not refused as the end of a turn never opened"
    );
    assert_eq!(saved, [1, 2]);
    assert_eq!(
        header_and_events(&fixture.path, &fixture.key()).await,
        (None, 2),
        "a session Central never registered keeps no workspace"
    );
    fixture.stop.cancel();
}

/// R48 and D41: a lasting save that waits on its registration lookup is the session's unanswered
/// work from the moment it is published, so a lookup held past the recording budget holds the
/// next turn, and the save's commit admits it again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_save_waiting_on_its_registration_lookup_holds_new_turns_past_the_budget() {
    let fixture = Fixture::new(true).await;
    fixture
        .publisher
        .publish_rebase(fixture.stamp(1), baseline())
        .await;
    let before = fixture.recording();

    // The lookup cannot read the provider store while its lock is held.
    let held_lookup = fixture.provider_store.lock().await;
    let save = tokio::spawn(fixture.publisher.publish_commit(
        fixture.stamp(2),
        vec![started("turn-1")],
        0,
    ));
    fixture
        .clock
        .advance(Duration::from_millis(2_000))
        .expect("advance the injected clock");
    let while_held = fixture.recording();
    let log_while_held = header_and_events(&fixture.path, &fixture.key()).await;
    drop(held_lookup);
    let saved = save.await.expect("publication");
    let once_saved = fixture.recording();
    let log_once_saved = header_and_events(&fixture.path, &fixture.key()).await;

    assert_eq!(before, (NewTurnAdmission::Admitted, true));
    assert_eq!(
        while_held,
        (
            NewTurnAdmission::RefusedWhileBehind(RecordingBehindReason::Overdue),
            false
        ),
        "the save waiting on its lookup past the budget is overdue work of the session"
    );
    assert_eq!(
        log_while_held,
        (None, 0),
        "the save had not reached the log: only its lookup held it"
    );
    assert_eq!(saved, DurablePublicationOutcome::Applied);
    assert_eq!(
        once_saved,
        (NewTurnAdmission::Admitted, true),
        "the committed save leaves no work behind and the next turn is admitted"
    );
    assert_eq!(log_once_saved, (Some(REGISTERED_WORKSPACE.to_owned()), 1));
    fixture.stop.cancel();
}

/// A publication cancelled while its save waits on the registration lookup takes the save's
/// counted work with it: nothing stays unanswered and the session is not held.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_save_cancelled_before_it_reaches_the_writer_leaves_no_work_behind() {
    let fixture = Fixture::new(true).await;
    fixture
        .publisher
        .publish_rebase(fixture.stamp(1), baseline())
        .await;
    let held_lookup = fixture.provider_store.lock().await;
    let save = tokio::spawn(fixture.publisher.publish_commit(
        fixture.stamp(2),
        vec![started("turn-1")],
        0,
    ));
    let while_reserved = fixture.recording();

    save.abort();
    let cancelled = save.await;
    fixture
        .clock
        .advance(Duration::from_millis(2_000))
        .expect("advance the injected clock");
    let after_cancel = fixture.recording();
    drop(held_lookup);
    let log_after_cancel = header_and_events(&fixture.path, &fixture.key()).await;

    assert_eq!(
        while_reserved,
        (NewTurnAdmission::Admitted, false),
        "the waiting save is counted, and still within the budget"
    );
    assert!(
        cancelled.is_err_and(|error| error.is_cancelled()),
        "the publication was cancelled before its save"
    );
    assert_eq!(
        after_cancel,
        (NewTurnAdmission::Admitted, true),
        "a cancelled save is no longer the session's work, however long ago it was published"
    );
    assert_eq!(log_after_cancel, (None, 0), "nothing was saved");
    fixture.stop.cancel();
}
