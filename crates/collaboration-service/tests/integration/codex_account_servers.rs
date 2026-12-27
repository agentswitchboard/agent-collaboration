//! Which Codex server a session's calls reach, with managed accounts beside the shared one.
#![expect(
    clippy::indexing_slicing,
    clippy::unwrap_used,
    reason = "Fixture setup and assertions abort on unexpected errors."
)]
use crate::codex_account_rig::{Account, FakeCodex, Rig, SERVICE, session};
use collaboration_contracts::{
    DeliveryPrecondition, LoadPolicy, RouteClaim, RoutePresence, SessionDeliveryRoute,
    UnstoredAttemptEvidenceSink,
    layer_zero::{DeliveryRequest, PreparedPush},
};
use collaboration_protocol::{DeliveryOutcome, MessageDelivery, SessionRef};
use collaboration_runtime::{
    CodexAppServerDeliveryRoute, CodexBackendRefusal, CodexBackendUse, NativeScheduledPromptRunner,
    ScheduledPromptOutcomes, ScheduledPromptTier, UnmaterializedThreadHolder,
};
use collaboration_service::ApplicationFixture;
use futures_util::{FutureExt as _, future::BoxFuture};
use std::sync::{Arc, Mutex};
use uuid::Uuid;
use workspace_model::s4b_schedule_wire::ScheduleRunOutcome;

#[path = "codex_account_servers/one_acp_connection.rs"]
mod one_acp_connection;
#[path = "codex_account_servers/session_lists.rs"]
mod session_lists;

fn thread() -> String {
    Uuid::now_v7().to_string()
}

/// The folder of the server that the rule chose, which names the server.
async fn chosen(
    rig: &Rig,
    target: &SessionRef,
    purpose: CodexBackendUse,
) -> Result<std::path::PathBuf, CodexBackendRefusal> {
    let backend = rig.servers.for_session(target, purpose).await?;
    Ok(backend.codex_home)
}

fn home(codex: &FakeCodex) -> Result<std::path::PathBuf, CodexBackendRefusal> {
    Ok(codex.home().to_owned())
}

#[tokio::test]
async fn a_session_is_on_its_accounts_server_and_every_other_one_on_the_shared() {
    let rig = Rig::new().await;
    let [first, second] = &rig.accounts.0;
    let owned = rig.save(&thread(), None).await;
    let managed = rig.save(&thread(), Some(second)).await;
    for purpose in [CodexBackendUse::Observe, CodexBackendUse::Dispatch] {
        assert_eq!(chosen(&rig, &owned, purpose).await, home(&rig.shared));
    }
    // Looking starts nothing. Work starts that account's server once, and no other.
    let look = chosen(&rig, &managed, CodexBackendUse::Observe).await;
    assert_eq!(look, Err(CodexBackendRefusal::NotRunning));
    assert_eq!((first.starts(), second.starts()), (0, 0));
    for purpose in [CodexBackendUse::Dispatch, CodexBackendUse::Observe] {
        assert_eq!(chosen(&rig, &managed, purpose).await, home(&second.codex));
    }
    assert_eq!((first.starts(), second.starts()), (0, 1));
}

/// The Router stores no row for a thread that a person forked or began inside a managed
/// session. The folder that has the thread says whose it is.
#[tokio::test]
async fn a_thread_without_a_row_is_found_by_its_folder() {
    let rig = Rig::new().await;
    let [first, second] = &rig.accounts.0;
    let (owned, forked, archived, unknown) = (thread(), thread(), thread(), thread());
    rig.shared.store_thread(&owned, false).await;
    second.codex.store_thread(&forked, false).await;
    second.codex.store_thread(&archived, true).await;
    let dispatched = async |id: &str| chosen(&rig, &session(id), CodexBackendUse::Dispatch).await;
    assert_eq!(dispatched(&unknown).await, home(&rig.shared));
    assert_eq!(dispatched(&owned).await, home(&rig.shared));
    assert_eq!(dispatched(&forked).await, home(&second.codex));
    assert_eq!(dispatched(&archived).await, home(&second.codex));

    // An account folder that cannot be read concerns neither the owner's own thread nor one
    // that another folder has. It might hold the unknown one, so that one is not guessed.
    first.codex.break_catalogue();
    assert_eq!(dispatched(&owned).await, home(&rig.shared));
    assert_eq!(dispatched(&forked).await, home(&second.codex));
    let refused = dispatched(&unknown).await;
    assert_eq!(refused, Err(CodexBackendRefusal::Unavailable));
    assert_eq!(first.starts(), 0);
}

fn route(rig: &Rig) -> CodexAppServerDeliveryRoute {
    CodexAppServerDeliveryRoute::new(
        SERVICE.to_owned().try_into().unwrap(),
        rig.endpoints.clone(),
        rig.servers.clone(),
        Arc::new(UnmaterializedThreadHolder::new()),
    )
}

async fn deliver(route: &CodexAppServerDeliveryRoute, target: &SessionRef) -> DeliveryOutcome {
    let push = thread();
    let request = DeliveryRequest {
        payload: PreparedPush {
            push_id: push.clone().try_into().unwrap(),
            line: format!("hello · router://{SERVICE}/push/{push}")
                .try_into()
                .unwrap(),
            load_policy: LoadPolicy::MayLoad,
        },
        target: target.clone(),
        mode: MessageDelivery::Auto,
        precondition: DeliveryPrecondition::Unpinned,
        correlation: push.try_into().unwrap(),
        attempt: agent_automation::AttemptId::generate(),
    };
    let delivered = route.deliver(request, &UnstoredAttemptEvidenceSink).await;
    delivered.unwrap().receipt().outcome.clone()
}

/// A row that cannot be read may belong to a managed session. Nobody may take it for the
/// owner's own: no server is called and none is started.
#[tokio::test]
async fn a_session_whose_account_cannot_be_read_reaches_no_server() {
    let rig = Rig::new().await;
    let [first, _] = &rig.accounts.0;
    let target = rig.save(&thread(), Some(first)).await;
    rig.damage_account_of(&target).await;
    for purpose in [CodexBackendUse::Observe, CodexBackendUse::Dispatch] {
        let refused = chosen(&rig, &target, purpose).await;
        assert_eq!(refused, Err(CodexBackendRefusal::Unavailable));
    }
    let route = route(&rig);
    let outcome = deliver(&route, &target).await;
    assert!(
        matches!(
            outcome,
            DeliveryOutcome::NotSubmitted {
                retryable: true,
                ..
            }
        ),
        "{outcome:?}"
    );
    let presence = route.presence(&target).await.unwrap();
    assert!(matches!(presence, RoutePresence::Unreachable { .. }));
    for codex in rig.codexes() {
        assert_eq!(codex.take_calls(), []);
    }
    assert!(rig.accounts.0.iter().all(|account| account.starts() == 0));
}

#[derive(Default)]
struct Outcomes(Mutex<Vec<ScheduleRunOutcome>>);
impl ScheduledPromptOutcomes for Outcomes {
    fn report(&self, outcome: ScheduleRunOutcome) -> BoxFuture<'_, ()> {
        self.0.lock().unwrap().push(outcome);
        Box::pin(std::future::ready(()))
    }
}

/// A message, a wake (which is a message), a scheduled run, presence, inspection, rename and
/// interrupt each reach the server of the session's account and no other.
#[tokio::test]
async fn every_call_reaches_only_the_server_of_the_session() {
    let rig = Rig::new().await;
    let [first, second] = &rig.accounts.0;
    let sessions = [
        rig.save(&thread(), None).await,
        rig.save(&thread(), Some(first)).await,
        rig.save(&thread(), Some(second)).await,
    ];
    let route = route(&rig);
    let clock = Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let runner = NativeScheduledPromptRunner::new(
        rig.servers.clone(),
        Arc::new(UnmaterializedThreadHolder::new()),
        clock,
    );
    let application = ApplicationFixture::new(SERVICE, SERVICE)
        .unwrap()
        .with_endpoints(vec![rig.description.clone()])
        .unwrap()
        .with_codex_servers(rig.servers.clone());
    let served = crate::served_api::ServedApi::start(application).unwrap();
    let client = served.client("account-servers").await.unwrap();

    for (server, target) in sessions.iter().enumerate() {
        let outcome = deliver(&route, target).await;
        assert!(
            matches!(
                outcome,
                DeliveryOutcome::Started
                    | DeliveryOutcome::StartedOrSteered
                    | DeliveryOutcome::Queued
            ),
            "{outcome:?}"
        );
        rig.assert_only(server, target, "a message");

        assert_eq!(
            route.presence(target).await.unwrap(),
            RoutePresence::Running
        );
        rig.assert_only(server, target, "presence");

        let outcomes = Outcomes::default();
        let id = String::from(target.session_id.clone());
        runner.try_execute(&id, "scheduled work", &outcomes).await;
        let reported = outcomes.0.into_inner().unwrap();
        assert!(
            matches!(reported.last(), Some(ScheduleRunOutcome::TurnFinished {})),
            "{reported:?}"
        );
        rig.assert_only(server, target, "a scheduled run");

        let generation = rig.codexes()[server].generation();
        let inspected = client.inspect_session(target).await.unwrap();
        assert_eq!(inspected.generation, generation);
        rig.assert_only(server, target, "inspection");

        let renamed = client
            .rename_session(collaboration_protocol::NativeRenameParams {
                target: target.clone(),
                name: format!("Session {server}"),
            })
            .await
            .unwrap();
        assert_eq!(renamed.name, format!("Session {server}"));
        rig.assert_only(server, target, "rename");

        client
            .interrupt_turn(target, &generation, "turn-one")
            .await
            .unwrap();
        rig.assert_only(server, target, "interrupt");
    }
    assert_eq!((first.starts(), second.starts()), (1, 1));
    drop(client);
    served.stop().await.unwrap();
}

/// Looking at a session of a stopped server says that a message would wake it, and starts
/// nothing. The message then does.
#[tokio::test]
async fn looking_at_a_stopped_server_starts_nothing_and_a_message_starts_it() {
    let rig = Rig::new().await;
    let [first, _] = &rig.accounts.0;
    let target = rig.save(&thread(), Some(first)).await;
    let route = route(&rig);
    assert_eq!(
        route.presence(&target).await.unwrap(),
        RoutePresence::Wakeable
    );
    let claim = route.claim(&target).await.unwrap().into_claim();
    assert!(matches!(claim, RouteClaim::Holds), "{claim:?}");
    assert_eq!(first.starts(), 0);

    // A start that takes its time ends no message: it is sent when the server is there.
    first.may_start.send_replace(false);
    let mut delivering = Box::pin(deliver(&route, &target));
    assert!(delivering.as_mut().now_or_never().is_none());
    tokio::select! {
        early = &mut delivering => panic!("not delivered to a server that starts: {early:?}"),
        () = first.asked_to_start() => {}
    }
    first.may_start.send_replace(true);
    let outcome = delivering.await;
    assert!(
        !matches!(outcome, DeliveryOutcome::NotSubmitted { .. }),
        "{outcome:?}"
    );
    rig.assert_only(1, &target, "the message");
    assert_eq!(first.starts(), 1);
}

/// The account whose server a test retires or holds.
fn first_account(rig: &Rig) -> &Account {
    let [first, _] = &rig.accounts.0;
    first
}

/// A client on this Mac that watches a session asks the Router where it is. The client, its
/// call and the servers' sockets are real.
#[tokio::test]
async fn a_client_watches_a_session_on_the_server_that_has_it() {
    use collaboration_client::{CollaborationAccess, NativeObservation};
    use collaboration_protocol::{
        CodexSessionServer, CodexSessionServerPurpose, CodexSessionServerRequest,
    };
    let rig = Rig::new().await;
    let [first, second] = &rig.accounts.0;
    let owned = rig.save(&thread(), None).await;
    let managed = rig.save(&thread(), Some(second)).await;
    let application = ApplicationFixture::new(SERVICE, SERVICE)
        .unwrap()
        .with_endpoints(vec![rig.description.clone()])
        .unwrap()
        .with_codex_servers(rig.servers.clone());
    let served = crate::served_api::ServedApi::start(application).unwrap();
    let client = served.client("watcher").await.unwrap();
    let server_of = async |target: &SessionRef, purpose| {
        let request = CodexSessionServerRequest {
            session_id: target.session_id.clone(),
            purpose,
        };
        client.codex_session_server(request).await.unwrap()
    };
    let access = CollaborationAccess::api(served.directory());

    let observe = CodexSessionServerPurpose::Observe;
    let shared = server_of(&owned, observe).await;
    assert_eq!(shared, CodexSessionServer::Shared);
    let stopped = server_of(&managed, observe).await;
    assert_eq!(stopped, CodexSessionServer::NotRunning);
    let refused = NativeObservation::attach(&access, managed.clone()).await;
    let refused = format!("{:?}", refused.err().unwrap());
    assert!(refused.contains("not running"), "{refused}");
    assert_eq!((first.starts(), second.starts()), (0, 0));

    let opened = server_of(&managed, CodexSessionServerPurpose::Open).await;
    let running = CodexSessionServer::Account {
        codex_home: second.codex.home().to_owned(),
        socket: second.codex.home().join("n.sock"),
        generation: second.codex.generation(),
    };
    assert_eq!(opened, running);
    assert_eq!((first.starts(), second.starts()), (0, 1));
    let watched = NativeObservation::attach(&access, managed.clone()).await;
    assert_eq!(watched.unwrap().generation(), &second.codex.generation());
    let resumed = ("thread/resume".to_owned(), managed_thread(&managed));
    assert!(second.codex.take_calls().contains(&resumed));
    assert!(rig.shared.take_calls().is_empty());
    assert!(first.codex.take_calls().is_empty());
}

fn managed_thread(target: &SessionRef) -> String {
    target.session_id.clone().into()
}
