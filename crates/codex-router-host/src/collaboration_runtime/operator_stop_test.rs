//! Exercise the foreground Host's operator socket and signal listener with its
//! own session-log writer. Only native Codex and router health use fixtures.
use super::super::session_log_lifecycle::SessionLogLifecycle;
use crate::{
    AppServerLaunchPlan, ChildCommandSpec, ChildOutput, HostConfig, HostConfigInputs,
    HostCoordinationPaths, HostDeadlines, HostExit, HostInstance, HostRuntime,
    ManagedChildLaunchPlans, ManagedUpdateInputs, OperatorFrame, OperatorRequest,
    decode_operator_frame, encode_operator_request,
};
use codex_router_test_support::router_health::PersistentRouterHealthFixture;
use std::{io, path::Path, sync::Arc};
use switchboard_session_events::{SESSION_LOG_FILE_NAME, SessionLogWriter};
use switchboard_session_log::{
    SessionLogEventPayload, SessionLogKey, SessionLogSessionInput, SessionLogStore,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixStream,
    sync::mpsc,
};
use tokio_util::sync::CancellationToken;
use tracing_subscriber::layer::SubscriberExt;

const CHILD_SOCKET: &str = "ROUTER_OPERATOR_STOP_FIXTURE_SOCKET";
const SESSION: &str = "held-stop-record";
type TestResult = Result<(), Box<dyn std::error::Error>>;

#[derive(Clone, Default)]
struct SaveGate {
    stopping: CancellationToken,
    release: CancellationToken,
}

tokio::task_local! {
    static SAVE: SaveGate;
}

// Queue one real write under the Host's approval log tracker. The shutdown
// signal lets the client send its second request strictly inside retirement.
pub(super) fn hold_save_if_requested(
    lifecycle: &SessionLogLifecycle,
    writer: &Arc<SessionLogWriter>,
    shutdown: &CancellationToken,
) {
    let Ok(gate) = SAVE.try_with(Clone::clone) else {
        return;
    };
    let writer = writer.clone();
    let shutdown = shutdown.clone();
    lifecycle.approval_log_effects().spawn(async move {
        shutdown.cancelled().await;
        gate.stopping.cancel();
        gate.release.cancelled().await;
        let session = SessionLogSessionInput {
            session_key: SessionLogKey::new(SESSION),
            agent_kind: None,
            agent_session_id: None,
        };
        let event = writer.new_event(SessionLogEventPayload::TurnStarted {
            turn_id: "kept".parse().unwrap(),
        });
        writer
            .commit_events(session.session_key.clone(), Some(session), vec![event])
            .await
            .unwrap();
    });
}

#[tokio::test]
async fn native_child_entrypoint() -> TestResult {
    let Some(socket) = std::env::var_os(CHILD_SOCKET) else {
        return Ok(());
    };
    codex_router_test_support::native_app_server::run_native_app_server_fixture(
        Path::new(&socket),
        "1.2.3",
        None,
    )
    .await
}

async fn send(paths: &HostCoordinationPaths, request: OperatorRequest) -> UnixStream {
    let mut stream = UnixStream::connect(paths.operator_socket()).await.unwrap();
    stream
        .write_all(&encode_operator_request(&request).unwrap())
        .await
        .unwrap();
    stream.shutdown().await.unwrap();
    stream
}

async fn assert_unanswered(mut stream: UnixStream) {
    let mut response = Vec::new();
    if let Err(error) = stream.read_to_end(&mut response).await {
        assert_eq!(error.kind(), io::ErrorKind::ConnectionReset);
    }
    assert!(
        response.is_empty(),
        "operator request answered after stop began"
    );
}

struct Rejections(mpsc::UnboundedSender<Vec<(String, String)>>);

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for Rejections {
    fn on_event(&self, event: &tracing::Event<'_>, _: tracing_subscriber::layer::Context<'_, S>) {
        if *event.metadata().level() != tracing::Level::WARN {
            return;
        }
        let mut fields = Vec::new();
        event.record(
            &mut |key: &tracing::field::Field, value: &dyn std::fmt::Debug| {
                fields.push((key.name().to_owned(), format!("{value:?}")));
            },
        );
        if fields
            .iter()
            .any(|(key, value)| key == "message" && value == "Host declined operator connection")
        {
            self.0.send(fields).unwrap();
        }
    }
}

#[tokio::test(flavor = "current_thread")]
async fn status_then_retry_stops_the_host_and_further_requests_leave_the_held_save_intact() {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};

    let root = tempfile::tempdir_in("/tmp").unwrap();
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let paths = HostCoordinationPaths::for_router_root(root.path());
    let instance = HostInstance::acquire(paths.clone()).unwrap();
    // On macOS this caller is gone before accept. Linux retains credentials,
    // so use an empty connection there rather than sending a valid stop.
    #[cfg(target_os = "macos")]
    drop(send(&paths, OperatorRequest::StopHost).await);
    #[cfg(not(target_os = "macos"))]
    drop(UnixStream::connect(paths.operator_socket()).await.unwrap());
    let router = PersistentRouterHealthFixture::start().await.unwrap();
    let native = root.path().join("native.sock");
    let collaboration = root.path().join("collab");
    let home = root.path().join("codex");
    let peers = root.path().join("peers");
    for directory in [&home, &peers, &collaboration] {
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(directory)
            .unwrap();
    }
    let executable = std::env::current_exe().unwrap();
    let module = module_path!().split_once("::").unwrap().1;
    let selector = format!("{module}::native_child_entrypoint");
    let command = ChildCommandSpec::new(executable.clone())
        .with_arguments(["--exact", selector.as_str(), "--nocapture"])
        .with_environment(CHILD_SOCKET, &native)
        .with_environment("CODEX_HOME", &home)
        .with_output(ChildOutput::Null);
    let identity = codex_native_integration::executable_identity(&executable)
        .await
        .unwrap();
    let plan = AppServerLaunchPlan::new(command, identity, "1.2.3".to_owned());
    let config = HostConfig::new(HostConfigInputs {
        coordination_paths: paths.clone(),
        router_endpoint: router.address(),
        mcp_bind: "127.0.0.1:0".parse().unwrap(),
        app_server_socket: native,
        managed_executable: executable,
        deadlines: HostDeadlines::production(),
    })
    .with_collaboration_directory(collaboration.clone(), home)
    .with_collaboration_peer_registry_directory(peers)
    .with_own_program_policy(super::runtime_start_entrypoints::runtime_test_own_program_policy());
    let gate = SaveGate::default();
    let (sender, mut warnings) = mpsc::unbounded_channel();
    let _subscriber =
        tracing::subscriber::set_default(tracing_subscriber::registry().with(Rejections(sender)));
    let host = HostRuntime::run_acquired(
        config,
        ManagedChildLaunchPlans::new(None, plan),
        ManagedUpdateInputs::production(),
        instance,
    );
    let mut status = send(&paths, OperatorRequest::Status).await;
    let mut running = tokio::spawn(SAVE.scope(gate.clone(), host));
    let mut frames = Vec::new();
    let read = tokio::select! {
        biased;
        exit = &mut running => panic!("Host ended before status: {exit:?}"),
        read = status.read_to_end(&mut frames) => read,
    };
    // HostInstance unlinks the socket before the signal listener finishes
    // closing. An EOF or reset can therefore precede the task's exit.
    if running.is_finished() || !paths.operator_socket().exists() {
        panic!("Host ended before status: {:?}", running.await);
    }
    read.expect("read Host status");
    assert!(
        frames
            .split(|b| *b == b'\n')
            .any(|line| matches!(decode_operator_frame(line),
        Ok(OperatorFrame::Terminal(answer)) if answer.request() == &OperatorRequest::Status))
    );
    let _retry = send(&paths, OperatorRequest::StopHost).await;
    tokio::select! {
        () = gate.stopping.cancelled() => {}
        exit = &mut running => panic!("Host ended before draining the log: {exit:?}"),
    }
    let unanswered = send(&paths, OperatorRequest::Status).await;
    let repeated = send(&paths, OperatorRequest::StopHost).await;
    let mut byte = [0u8; 1];
    assert!(
        matches!(unanswered.try_read(&mut byte), Err(error) if error.kind() == io::ErrorKind::WouldBlock)
    );
    assert!(!running.is_finished());
    gate.release.cancel();
    assert_eq!(running.await.unwrap().unwrap(), HostExit::Signal);
    router.finish().await.unwrap();
    assert_unanswered(unanswered).await;
    assert_unanswered(repeated).await;
    let mut log = SessionLogStore::open(&collaboration.join(SESSION_LOG_FILE_NAME))
        .await
        .unwrap();
    let head = log
        .head(&SessionLogKey::new(SESSION))
        .await
        .unwrap()
        .unwrap();
    let records = log.events_after(&head.history_id, 0, 2).await.unwrap();
    let [record] = records.as_slice() else {
        panic!("expected one held save")
    };
    assert!(
        matches!(&record.record.payload, SessionLogEventPayload::TurnStarted {turn_id} if turn_id.as_str() == "kept")
    );

    // A dropped caller must leave exactly one bounded warning. No identifiers
    // from the caller or the filesystem belong in this event.
    #[cfg(target_os = "macos")]
    {
        let fields = warnings.try_recv().expect("missing peer rejection");
        assert_eq!(fields.len(), 2);
        assert!(fields.contains(&("reason".to_owned(), "\"callerNotVerified\"".to_owned())));
    }
    assert!(
        warnings.try_recv().is_err(),
        "unexpected operator rejection"
    );
}
