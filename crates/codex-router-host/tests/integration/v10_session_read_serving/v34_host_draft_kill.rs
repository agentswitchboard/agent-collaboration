//! A separate process owns the real Host runtime. Central, the enrollment and
//! the private root outlive it, so recovery reads exactly the killed writer's file.
use std::{
    os::unix::{fs::PermissionsExt, process::ExitStatusExt},
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};

use codex_router_host::{
    CollaborationRuntime, CollaborationRuntimeInputs, ExternalProviderLaunchBinding,
    ExternalProviderStartup, HostCoordinationPaths, HostInstance, HostMessageSystemFixture,
    MessageSystemTestStart,
};
use codex_router_secret_store::data_key_custody::KeychainDataKeyCustody;
use collaboration_central_conformance::signin_fixtures::OWNER;
use collaboration_protocol::{ProviderIdentity, SessionRef};
use router_clock::{ManualClock, RuntimeClock, SystemRuntimeClock, timeout};
use rustix::process::{Pid, Signal, kill_process, test_kill_process};
use serde::{Deserialize, Serialize};
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use switchboard_central_link::{
    DialAddress,
    link_driver::{DriverSettings, LinkDriver},
};
use switchboard_machine_enrollment::SecretValue;
use switchboard_machine_enrollment_store::test_support::open_fixture_store;
use switchboard_message_system::test_support::{
    EPOCH, FixtureDiscovery, FixtureRefresh, LinkFixture, start_with_link_fixture,
};
use switchboard_session_calls::{
    FollowFrame, FollowRequest, FollowStart, PageRequest, PageSelector, ReadContractVersion,
};
use switchboard_session_events::{DRAFT_SAVE_TICK, SESSION_LOG_FILE_NAME};
use switchboard_session_read_service::ReadLimits;
use switchboard_ticket_authority::LocalOwnerProofAuthority;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{UnixListener, UnixStream},
    sync::{mpsc, watch},
};
use workspace_ids::{AttachmentGeneration, MachineId, SessionReadAddress};

use super::{
    live_session::{create_on, submit_prompt},
    read_client::{DirectReader, ticket_credential},
    stack::{
        Exposure, FixtureSessionKey, StackSessions, V10Stack, central_with_ticket_key,
        enroll_mac_with_refresh,
    },
};

const CHILD_ROOT: &str = "V34_CHILD_PRIVATE_ROOT";
const AGENT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/v34-streaming-agent.ts"
);
const FIRST: &str = "first-interval ";
const SECOND: &str = "second-interval ";
const THIRD: &str = "third-interval ";
const TAIL: &str = "unsaved-tail";

// Sent over the child's private stdin only. Neither the ready marker nor argv contains credentials.
#[derive(Serialize, Deserialize)]
struct ChildInputs {
    machine: MachineId,
    session: SessionRef,
    link: String,
    enrollment: String,
    bearer: String,
    ticket: String,
    extra: bool,
}

#[derive(Serialize, Deserialize)]
struct Ready {
    session_id: String,
    history: String,
    item_id: String,
    head: i64,
    agent_pid: i32,
    ages_ms: Vec<i64>,
}

fn message_system(
    root: PathBuf,
    inputs: &ChildInputs,
    ready: watch::Sender<bool>,
) -> HostMessageSystemFixture {
    let link = DialAddress::test_loopback(&inputs.link).expect("loopback");
    let machine = inputs.machine.clone();
    let refresh = FixtureRefresh {
        enrollment_id: inputs.enrollment.parse().expect("enrollment"),
        bearer: SecretValue::new(inputs.bearer.clone()).expect("grant"),
    };
    HostMessageSystemFixture::new(move |roots, clock, recipients, events| {
        let (root, machine, link, refresh) =
            (root.clone(), machine.clone(), link.clone(), refresh.clone());
        let events = events.with_ticket_readiness(ready.clone());
        Box::pin(async move {
            let store = open_fixture_store(&root, machine.clone(), clock.clone()).await;
            let (discovery, _) = mpsc::unbounded_channel();
            start_with_link_fixture(
                roots,
                machine,
                store,
                clock,
                recipients,
                events,
                LinkFixture {
                    discovery: FixtureDiscovery(discovery),
                    refresh,
                    run_driver: move |mut driver: LinkDriver<_, _>| {
                        let link = link.clone();
                        async move {
                            let binding = driver
                                .settings
                                .wait_for(|s| s.address.is_ok())
                                .await
                                .expect("settings")
                                .binding
                                .clone();
                            let (_settings, updates) = watch::channel(DriverSettings {
                                binding,
                                address: Ok(link),
                            });
                            driver.settings = updates;
                            driver.run().await;
                        }
                    },
                },
            )
        })
    })
}

async fn start_child(
    root: &Path,
    inputs: &ChildInputs,
    clock: Arc<ManualClock>,
) -> CollaborationRuntime {
    let mut launch = ExternalProviderLaunchBinding::claude(
        "node".into(),
        vec![
            AGENT.into(),
            root.join("steps.sock").display().to_string(),
            root.join("agent-alive.sock").display().to_string(),
        ],
    )
    .expect("Claude launch");
    codex_router_test_support::global_claude_fixture::declare_global_claude_fixture(
        root,
        &mut launch.launch.environment,
    )
    .expect("executable");
    let (ready, mut observed) = watch::channel(false);
    let runtime = CollaborationRuntime::runtime_test_start_with_message_system(
        CollaborationRuntimeInputs {
            mcp_stdio_bridge: None,
            directory: root.join("c"),
            codex_home: root.join("codex"),
            backend_socket: root.join("b.sock"),
            mcp_bind: "127.0.0.1:0".parse().expect("loopback"),
            native_schema: None,
            peer_registry_directory: Some(root.join("peers")),
            remote_control_server_name: None,
            owner_human_id: Some(OWNER.to_owned().try_into().expect("owner")),
        },
        vec![ExternalProviderStartup::Launch(launch)],
        MessageSystemTestStart {
            router_root: root.to_owned(),
            message_system: message_system(root.to_owned(), inputs, ready),
            local_owner_proofs: LocalOwnerProofAuthority::new(rustix::process::geteuid().as_raw())
                .expect("proof")
                .verifier(),
            tailscale: None,
            session_key_custody: Some(KeychainDataKeyCustody::with_keychain(
                root.join("secrets"),
                Arc::new(FixtureSessionKey),
            )),
        },
        clock,
    )
    .await
    .expect("Host runtime");
    observed
        .wait_for(|value| *value)
        .await
        .expect("ticket feed");
    runtime
}

async fn read_log(root: &Path) -> SqliteConnection {
    SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(root.join("c").join(SESSION_LOG_FILE_NAME))
            .read_only(true),
    )
    .await
    .expect("read-only log")
}

async fn head(db: &mut SqliteConnection, history: &str) -> i64 {
    sqlx::query_scalar("SELECT newest_event_number FROM session_histories WHERE history_id=?")
        .bind(history)
        .fetch_one(db)
        .await
        .expect("head")
}

type DraftRow = (i64, String, String, i64);

async fn rows(db: &mut SqliteConnection, history: &str, item: &str) -> Vec<DraftRow> {
    sqlx::query_as(
        "SELECT ordinal, layout, text, captured_at FROM session_drafts \
         WHERE history_id = ? AND item_id = ? ORDER BY ordinal",
    )
    .bind(history)
    .bind(item)
    .fetch_all(db)
    .await
    .expect("rows")
}

async fn live_prefix(
    reader: &DirectReader,
    clock: &ManualClock,
    request: &serde_json::Value,
    ticket: &str,
    prefix: &str,
) -> (String, String) {
    let interval = ReadLimits::default().text_batch_interval;
    for _ in 0..512 {
        let checkpoint = clock.wait_checkpoint();
        let mut follow = reader.open_follow(request, ticket).await.expect("follow");
        let first = follow
            .next_message()
            .await
            .expect("baseline")
            .expect("frame");
        let Ok(FollowFrame::Baseline {
            history_id, items, ..
        }) = serde_json::from_value::<FollowFrame>(first["params"]["frame"].clone())
        else {
            tokio::task::yield_now().await;
            continue;
        };
        super::live_claude_haiku::checked_follow(&first["params"]["frame"]);
        if !items.iter().any(|item| {
            matches!(
                item.body,
                switchboard_session_payloads::ItemBody::Assistant { .. }
            )
        }) {
            continue;
        }
        // Copied OpenText needs no timer, but new text waits for a batch tick.
        // The journal can arm the same wait on arrival, so either signals a fresh copy is available.
        let deadline = clock.monotonic_now().after(interval);
        let next = tokio::select! {
            biased;
            message = follow.next_message() => message.expect("open text").expect("live frame"),
            () = async {
                while !clock.wait_registrations_since(checkpoint)
                    .iter()
                    .any(|wait| wait.deadline == deadline)
                {
                    tokio::task::yield_now().await;
                }
            } => continue,
        };
        let frame = super::live_claude_haiku::checked_follow(&next["params"]["frame"]);
        if let FollowFrame::OpenText { item_id, text, .. } = frame
            && text.text() == prefix
        {
            return (history_id.to_string(), item_id.as_str().to_owned());
        }
    }
    panic!("no live open text matched the controlled prefix");
}

#[tokio::test]
async fn v34_host_draft_kill_child() {
    let Some(root) = std::env::var_os(CHILD_ROOT).map(PathBuf::from) else {
        return;
    };
    let inputs: ChildInputs =
        serde_json::from_reader(std::io::stdin().lock()).expect("parent input");
    collaboration_central_tokio::test_support::install_tls_provider().expect("TLS");
    let clock = Arc::new(ManualClock::new(EPOCH.parse().expect("epoch")));
    let listener = UnixListener::bind(root.join("steps.sock")).expect("steps");
    let runtime = Box::pin(start_child(&root, &inputs, clock.clone())).await;
    let supervisor = runtime.provider_supervisor_for_test().expect("supervisor");
    let owner = ProviderIdentity::Human {
        human_id: OWNER.to_owned().try_into().expect("owner"),
    };
    let target = create_on(
        "claude-local",
        &supervisor,
        &inputs.session,
        &root,
        owner.clone(),
        "019f0000-0000-7000-8000-00000000a451",
        None,
    )
    .await;
    let session_id = String::from(target.session_id.clone());
    let reader = DirectReader::unix_socket(&root.join("c/control.sock"));
    let request = serde_json::to_value(FollowRequest {
        address: SessionReadAddress {
            machine_id: inputs.machine,
            session_id: session_id.parse().expect("session"),
            attachment_generation: AttachmentGeneration::INITIAL,
        },
        start: FollowStart::BaselineAsOf { as_of: None },
        max_bytes: (1_u32 << 20).try_into().expect("limit"),
        read_version: ReadContractVersion::SERVED,
    })
    .expect("follow");
    submit_prompt(
        &supervisor,
        owner,
        &target,
        "019f0000-0000-7000-8000-00000000a452",
        "keep streaming",
    )
    .await;
    let (mut control, _) = listener.accept().await.expect("agent connected");
    let mut pid = String::new();
    BufReader::new(&mut control)
        .read_line(&mut pid)
        .await
        .expect("agent pid");
    let (history, item_id) = live_prefix(&reader, &clock, &request, &inputs.ticket, FIRST).await;
    let mut db = read_log(&root).await;
    let before = head(&mut db, &history).await;
    let mut prefix = String::new();
    let mut expected = Vec::new();
    let mut ages_ms = Vec::new();
    for (step, chunk) in [("", FIRST), ("step2\n", SECOND), ("extra\n", THIRD)] {
        if chunk == THIRD && !inputs.extra {
            break;
        }
        prefix.push_str(chunk);
        if !step.is_empty() {
            control.write_all(step.as_bytes()).await.expect("step");
            assert_eq!(
                live_prefix(&reader, &clock, &request, &inputs.ticket, &prefix).await,
                (history.clone(), item_id.clone())
            );
        }
        let arrived = clock.utc_now().timestamp_millis();
        let deadline = clock.monotonic_now().after(DRAFT_SAVE_TICK);
        clock.not_due_check_now(deadline).await;
        let waits = clock.active_waits();
        clock.advance(DRAFT_SAVE_TICK).expect("tick");
        // On this current-thread runtime the journal submits the rows in the
        // poll that consumes its timer. Then wait for the Host to answer them.
        for wait in waits.into_iter().filter(|wait| wait.deadline == deadline) {
            clock.wait_until_dropped(wait.id).await;
        }
        runtime.until_session_log_idle_for_test().await;
        let layout = if expected.is_empty() {
            "replace"
        } else {
            "append"
        };
        expected.push((
            i64::try_from(expected.len() + 1).expect("ordinal"),
            layout.to_owned(),
            chunk.to_owned(),
            clock.utc_now().timestamp_millis(),
        ));
        let actual = rows(&mut db, &history, &item_id).await;
        assert_eq!(actual, expected);
        let captured = actual.last().expect("draft").3;
        eprintln!(
            "V34 arrived={arrived} captured={captured} age_ms={}",
            captured - arrived
        );
        ages_ms.push(captured - arrived);
        assert_eq!(head(&mut db, &history).await, before);
    }
    control.write_all(b"step3\n").await.expect("tail");
    prefix.push_str(TAIL);
    assert_eq!(
        live_prefix(&reader, &clock, &request, &inputs.ticket, &prefix).await,
        (history.clone(), item_id.clone())
    );
    assert_eq!(rows(&mut db, &history, &item_id).await, expected);
    let head = head(&mut db, &history).await;
    assert_eq!(head, before);
    let marker = Ready {
        session_id,
        history,
        item_id,
        head,
        agent_pid: pid.trim().parse().expect("pid"),
        ages_ms,
    };
    std::fs::write(
        root.join("pending.json"),
        serde_json::to_vec(&marker).expect("marker"),
    )
    .expect("write");
    std::fs::rename(root.join("pending.json"), root.join("ready.json")).expect("publish marker");
    let _signal = UnixStream::connect(root.join("ready.sock"))
        .await
        .expect("notify parent");
    std::future::pending::<()>().await;
}

async fn kill_after_marker(stack: &V10Stack, refresh: FixtureRefresh, extra: bool) -> Ready {
    let root = stack.work_directory();
    let ready = UnixListener::bind(root.join("ready.sock")).expect("ready socket");
    let alive = UnixListener::bind(root.join("agent-alive.sock")).expect("agent liveness socket");
    let inputs = ChildInputs {
        machine: stack.machine.clone(),
        extra,
        session: stack.session.clone(),
        link: stack
            .central
            .url(stack.central.organization_id.as_str())
            .replacen("http://", "ws://", 1),
        enrollment: refresh.enrollment_id.to_string(),
        bearer: refresh.bearer.expose_secret().to_owned(),
        ticket: ticket_credential(&stack.owner_ticket().await),
    };
    let (_, module) = module_path!()
        .split_once("::")
        .expect("integration test module");
    let mut child =
        tokio::process::Command::new(std::env::current_exe().expect("signed test binary"))
            .args([
                "--exact",
                &format!("{module}::v34_host_draft_kill_child"),
                "--nocapture",
            ])
            .env(CHILD_ROOT, root)
            .stdin(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .expect("Host child");
    let mut pipe = child.stdin.take().expect("private pipe");
    pipe.write_all(&serde_json::to_vec(&inputs).expect("child input"))
        .await
        .expect("send setup");
    drop(pipe);
    tokio::select! {
        status = child.wait() => panic!("Host exited without a ready marker (check child selector): {status:?}"),
        signal = ready.accept() => { signal.expect("marker published"); }
    }
    let marker: Ready = serde_json::from_reader(
        std::fs::File::open(root.join("ready.json")).expect("ready marker"),
    )
    .expect("typed marker");
    // The marker follows the agent's connect. Only the OS exit watchdog uses
    // a running clock. Draft capture and recovery remain on the manual clock.
    let watchdog = SystemRuntimeClock::new();
    let (mut liveness, _) = timeout(&watchdog, Duration::from_secs(5), alive.accept())
        .await
        .expect("agent never connected")
        .expect("agent connection");
    let agent = Pid::from_raw(marker.agent_pid).expect("agent pid");
    test_kill_process(agent).expect("agent is live before the Host is killed");
    let pid = Pid::from_raw(i32::try_from(child.id().expect("child running")).expect("pid"))
        .expect("child pid");
    kill_process(pid, Signal::KILL).expect("SIGKILL fixture Host");
    assert_eq!(child.wait().await.expect("reap Host").signal(), Some(9));
    let mut byte = [0_u8; 1];
    let read = timeout(&watchdog, Duration::from_secs(5), liveness.read(&mut byte))
        .await
        .expect("agent did not exit on Host EOF")
        .expect("read liveness socket");
    // v34-streaming-agent.ts never closes its liveness socket itself. EOF
    // means the OS closed the descriptor when the agent process exited.
    assert_eq!(read, 0, "the agent exits without sending bytes");
    marker
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_killed_host_recovers_exact_last_saved_replace_and_append_draft_on_restart() {
    for extra in [false, true] {
        Box::pin(kill_and_restart(extra)).await;
    }
}

async fn kill_and_restart(extra: bool) {
    let clock = Arc::new(ManualClock::new(EPOCH.parse().expect("epoch")));
    let central = central_with_ticket_key(clock.clone()).await;
    let root = tempfile::Builder::new()
        .prefix("v34-")
        .tempdir_in("/tmp")
        .expect("private root");
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).expect("private");
    let (enrolled, machine, refresh) =
        enroll_mac_with_refresh(&central, root.path(), clock.clone(), None).await;
    let mut stack = V10Stack::prepare(
        Exposure::LoopbackOnly,
        StackSessions::Saved,
        clock,
        central,
        root,
        enrolled,
        machine,
    )
    .await;
    let marker = kill_after_marker(&stack, refresh, extra).await;
    let Ready {
        session_id,
        history,
        item_id,
        head: before,
        ages_ms,
        ..
    } = marker;
    let count = if extra { 3 } else { 2 };
    assert_eq!(ages_ms, vec![100; count]);
    let root = stack.work_directory().to_owned();
    let mut db = read_log(&root).await;
    let saved = rows(&mut db, &history, &item_id).await;
    let actual: Vec<_> = saved
        .iter()
        .map(|(number, layout, text, _)| (*number, layout.as_str(), text.as_str()))
        .collect();
    let mut wanted = vec![(1, "replace", FIRST), (2, "append", SECOND)];
    if extra {
        wanted.push((3, "append", THIRD));
    }
    assert_eq!(actual, wanted);
    assert_eq!(head(&mut db, &history).await, before);
    db.close().await.expect("reader closes");
    let instance = HostInstance::acquire(HostCoordinationPaths::for_router_root(&root))
        .expect("restart authority");
    instance
        .clear_stale_endpoint_sockets(&root.join("c"))
        .await
        .expect("clear killed Host sockets");
    stack
        .clock
        .advance(DRAFT_SAVE_TICK * u32::try_from(count).expect("ticks"))
        .expect("resume at kill instant");
    stack.start_runtime().await;
    let ticket = ticket_credential(&stack.owner_ticket().await);
    stack.inspect_when_ready(&ticket).await;
    let request = serde_json::to_value(PageRequest {
        address: stack.address_of(&session_id),
        selector: PageSelector::Newest,
        limit: 64.try_into().expect("limit"),
        max_bytes: (512_u32 * 1024).try_into().expect("bytes"),
        read_version: ReadContractVersion::SERVED,
    })
    .expect("page request");
    let answer = stack
        .reader
        .call("session_read_page", &request, Some(&ticket))
        .await
        .expect("recovered page");
    assert_eq!(answer.status, 200);
    let body = super::live_claude_haiku::checked_page(answer.structured());
    assert_eq!(body.history_id.as_str(), history);
    let matches: Vec<_> = body
        .items
        .iter()
        .filter(|item| item.id.as_str() == item_id)
        .collect();
    assert_eq!(matches.len(), 1);
    let item = serde_json::to_value(matches[0]).expect("item");
    assert_eq!(item["body"]["kind"], "assistant");
    assert_eq!(
        item["body"]["body"]["text"]["text"],
        format!("{FIRST}{SECOND}{}", if extra { THIRD } else { "" })
    );
    let mut db = read_log(&root).await;
    let repairs: Vec<(String, Option<String>)> = sqlx::query_as(
        "SELECT event_kind, item_id FROM session_events \
         WHERE history_id = ? AND event_number > ? ORDER BY event_number",
    )
    .bind(&history)
    .bind(before)
    .fetch_all(&mut db)
    .await
    .expect("repair events");
    assert_eq!(
        repairs,
        [
            ("itemInterrupted".into(), Some(item_id.clone())),
            ("turnInterrupted".into(), None)
        ]
    );
    assert!(rows(&mut db, &history, &item_id).await.is_empty());
    eprintln!(
        "V34 signal=9 ages_ms={ages_ms:?} drafts_before={count} drafts_after=0 item_interruptions=1 turn_interruptions=1"
    );
    db.close().await.expect("close");
    stack.stop().await;
    stack.central.close().await.expect("Central stops");
}
