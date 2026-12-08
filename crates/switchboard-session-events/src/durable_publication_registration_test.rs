//! D43: Central's registration, already known before a session's first lasting save, is
//! recorded on the log header in that save's own commit.

use std::{
    num::NonZeroUsize,
    sync::{Arc, Mutex},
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
use switchboard_session_store::{
    ProviderOperationStore, ProviderRegistrationAttachment, ProviderRegistrationLaunch,
    ProviderSessionBinding, ProviderSessionRecord,
};
use tokio_util::sync::CancellationToken;
use workspace_ids::WorkspaceId;

use super::super::{DurablePublicationOutcome, DurablePublisher, session_log_key};
use super::{baseline, fixed_v7, started};
use crate::{
    ProviderSessionEventHub, RecordingBudget, SessionLogWriter, owner_inbox::HubPublicationFact,
    owner_inbox::HubPublicationStamp,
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

fn reply(text: &str) -> Item {
    Item {
        id: "reply".parse().expect("item id"),
        turn: Some("turn-1".parse().expect("turn id")),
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_registration_known_before_the_first_save_is_bound_in_that_saves_own_commit() {
    let root = tempfile::tempdir().expect("temporary root");
    let path = root
        .path()
        .join(switchboard_session_log::SESSION_LOG_FILE_NAME);
    let mut provider_store = ProviderOperationStore::open(&root.path().join("operations.sqlite"))
        .await
        .expect("operations store");
    register(&mut provider_store, root.path()).await;
    let clock: Arc<dyn RuntimeClock> =
        Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    // Holds the writer just after the first commit that follows arming, before it answers.
    let armed: Arc<Mutex<Option<CommitGate>>> = Arc::default();
    let probe_gate = Arc::clone(&armed);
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
    tokio::spawn(writer_task.run(stop.clone()));
    let hub = Arc::new(
        ProviderSessionEventHub::new(Arc::new(tokio::sync::Mutex::new(provider_store)), clock)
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
    let stamp = |sequence| HubPublicationStamp {
        incarnation,
        sequence,
    };
    let key = session_log_key(&session);
    let known_to_the_hub = hub
        .registered_workspace(&session)
        .await
        .map(|(_central_id, workspace)| workspace.to_string());

    // A batch that saves nothing reaches its readers, then finds Central's registration; the
    // session has no log yet, so there is no header to bind.
    publisher.publish_rebase(stamp(1), baseline()).await;
    let settings_only = publisher
        .publish_commit(
            stamp(2),
            vec![HubPublicationFact::Event(SessionEvent::StateChanged {
                state: SessionState::Idle,
            })],
            0,
        )
        .await;
    let before_first_save = header_and_events(&path, key.as_str()).await;
    // The first lasting save: held just after its commit, before anything else can run.
    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    *armed.lock().expect("gate") = Some((entered_tx, release_rx));
    let first_save = tokio::spawn(publisher.publish_commit(stamp(3), vec![started("turn-1")], 0));
    tokio::task::spawn_blocking(move || entered_rx.recv())
        .await
        .expect("join")
        .expect("the first save committed");
    let at_its_commit = header_and_events(&path, key.as_str()).await;
    release_tx.send(()).expect("release the writer");
    let first_saved = first_save.await.expect("first save");
    // A searchable reply in the same session, then a workspace-scoped search through a
    // separate open of the log.
    for payload in [
        SessionLogEventPayload::ItemOpened { item: reply("") },
        SessionLogEventPayload::ItemFinished {
            item: reply("registered workspace words"),
        },
    ] {
        writer
            .commit_events(key.clone(), None, vec![writer.new_event(payload)])
            .await
            .expect("saved");
    }
    let mut searcher = SessionLogStore::open(&path).await.expect("a separate open");
    let scoped = |workspace: &str| {
        SearchReadScope::Workspaces(vec![
            WorkspaceId::try_from(workspace.to_owned()).expect("workspace"),
        ])
    };
    let in_registered = searcher
        .search("registered", &scoped(REGISTERED_WORKSPACE), 10)
        .await
        .expect("search")
        .len();
    let in_other = searcher
        .search("registered", &scoped(OTHER_WORKSPACE), 10)
        .await
        .expect("search")
        .len();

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
        (in_registered, in_other),
        (1, 0),
        "the registered workspace finds the session's words and another workspace does not"
    );
    stop.cancel();
}
