//! The real Host's idle timers, account-epoch changes and ACP stdio receipts.

use super::{
    AntigravityAccountId, AsyncSqliteStateStore, ReauthResult, Rig, Running, SessionRef,
    availability, child_pids, create_on, fs, kill_and_observe, new_identity,
    provider_proxy_database_path, reauthenticate, submit_provider_prompt,
};
use acp_provider_adapters::antigravity_profile_adapter::{
    AntigravityCliPort, NativeAntigravityCli,
};
use codex_router_host::{
    CacheWarmSetting, CollaborationRuntime, CollaborationRuntimeInputs,
    ExternalProviderLaunchBinding, ExternalProviderStartup,
};
use codex_router_state::antigravity_accounts::{AccountAuthState, AuthFence, EnrolledPrincipal};
use collaboration_client::{
    CollaborationClient, ConversationOperationResult, ConversationSettlementDetail,
};
use collaboration_protocol::{EndpointAvailability, EndpointRef, SessionId};
use router_clock::ClockNow as _;
use router_clock::WaitRegistration;
use serde::Deserialize;
use std::{io, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{UnixListener, UnixStream},
};

const WARM_INTERVAL: Duration = Duration::from_secs(25 * 60);
const PAST_WARM_DEADLINE: Duration = Duration::from_secs(26 * 60);
const WARM_TEXT: &str = "Cache warm: reply ok";
const DEFAULT_MODEL: &str = "gemini-4-neon";

#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct PromptReceipt {
    session_id: SessionId,
    text: String,
}

impl Rig {
    async fn start_with_cache_warming(&self) -> Running {
        let path = self.path();
        let mut binding =
            ExternalProviderLaunchBinding::antigravity(path.join("agy"), vec!["acp".into()])
                .unwrap()
                .with_cache_warm(CacheWarmSetting {
                    enabled: true,
                    every_minutes: 25,
                    max_pings: 3,
                });
        binding.antigravity_root = Some(path.to_owned());
        let host = Box::pin(
            CollaborationRuntime::runtime_test_start_with_provider_clock(
                CollaborationRuntimeInputs {
                    mcp_stdio_bridge: None,
                    directory: path.to_owned(),
                    codex_home: path.to_owned(),
                    backend_socket: path.join("unused.sock"),
                    mcp_bind: ([127, 0, 0, 1], 0).into(),
                    native_schema: None,
                    peer_registry_directory: None,
                    remote_control_server_name: None,
                    owner_human_id: None,
                },
                vec![ExternalProviderStartup::Launch(Box::new(binding))],
                self.clock.clone(),
            ),
        )
        .await
        .unwrap();
        let client = CollaborationClient::connect(path, "cache-warm-test", "1")
            .await
            .unwrap();
        let endpoint = client
            .list_endpoints()
            .await
            .unwrap()
            .endpoints
            .into_iter()
            .find(|endpoint| {
                String::from(endpoint.endpoint.endpoint_id.clone()) == "antigravity-local"
            })
            .unwrap()
            .endpoint;
        let actor = SessionRef {
            endpoint: EndpointRef {
                service_id: endpoint.service_id.clone(),
                endpoint_id: "codex-local".to_owned().try_into().unwrap(),
            },
            session_id: "operator".to_owned().try_into().unwrap(),
        };
        Running {
            host,
            client,
            endpoint,
            actor,
            cwd: path.display().to_string().try_into().unwrap(),
        }
    }
}

async fn fixture_barrier(listener: &UnixListener) -> UnixStream {
    let (mut stream, _) = listener.accept().await.unwrap();
    assert_eq!(stream.read_u8().await.unwrap(), b'R');
    stream
}

async fn release_fixture(mut stream: UnixStream) {
    stream.write_all(b"continue").await.unwrap();
    stream.shutdown().await.unwrap();
}

async fn create_pair(rig: &Rig, running: &Running) -> [SessionRef; 2] {
    // The first account has more quota. Hold its create so account 2 must take
    // the second one, then verify both pins against the real SQLite store.
    let path = rig.profile(0).join("before.sock");
    let listener = UnixListener::bind(&path).unwrap();
    let first = create_on(rig, running, 0);
    let second = async {
        let held = fixture_barrier(&listener).await;
        let session = create_on(rig, running, 1).await;
        fs::remove_file(&path).unwrap();
        release_fixture(held).await;
        session
    };
    let (first, second) = tokio::join!(first, second);
    [first, second]
}

fn prompt_receipts(rig: &Rig, index: usize) -> Vec<PromptReceipt> {
    let path = rig.profile(index).join("prompts.jsonl");
    match fs::read_to_string(&path) {
        Ok(receipts) => receipts
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(error) => panic!("cannot read prompt receipts for account {index}: {error}"),
    }
}

fn assert_warm_receipts(rig: &Rig, index: usize, session: Option<&SessionRef>) {
    let receipts = prompt_receipts(rig, index);
    let expected: Vec<_> = session
        .map(|target| PromptReceipt {
            session_id: target.session_id.clone(),
            text: WARM_TEXT.to_owned(),
        })
        .into_iter()
        .collect();
    let warm: Vec<_> = receipts
        .into_iter()
        .filter(|receipt| receipt.text == WARM_TEXT)
        .collect();
    assert_eq!(warm, expected, "warm receipts for account {index}");
}

fn assert_prompt_affinity(rig: &Rig, index: usize, session: &SessionRef, count: usize) {
    let receipts = prompt_receipts(rig, index);
    assert_eq!(receipts.len(), count, "prompt receipts for account {index}");
    for receipt in receipts {
        assert_eq!(
            receipt.session_id, session.session_id,
            "cross-account prompt"
        );
    }
}

async fn prompt_and_arm(rig: &Rig, running: &Running, session: &SessionRef) -> WaitRegistration {
    let checkpoint = rig.clock.wait_checkpoint();
    let result = submit_provider_prompt(&running.client, running.prompt(session))
        .await
        .unwrap();
    let ConversationOperationResult::Completed { settlement, .. } = result else {
        panic!("fixture prompt did not settle: {result:?}");
    };
    assert!(
        matches!(
            settlement.detail,
            ConversationSettlementDetail::ProviderPrompt { .. }
        ),
        "fixture prompt did not complete a provider turn: {settlement:?}"
    );
    let supervisor = running.host.provider_supervisor_for_test().unwrap();
    for _ in 0..256 {
        if supervisor
            .provider_cache_warm_model_for_test(session)
            .is_some()
        {
            break;
        }
        // Each endpoint response gives the snapshot observer a scheduling point.
        let _availability = availability(running).await;
    }
    assert_eq!(
        supervisor
            .provider_cache_warm_model_for_test(session)
            .map(|model| model.0)
            .as_deref(),
        Some(DEFAULT_MODEL),
        "the cache-warm observer must record {}",
        String::from(session.session_id.clone())
    );
    let deadline = rig
        .clock
        .monotonic_now()
        .checked_add(WARM_INTERVAL)
        .unwrap();
    rig.clock.not_due_check_now(deadline).await;
    running.host.until_session_log_idle_for_test().await;
    let mut waits = rig
        .clock
        .wait_registrations_since(checkpoint)
        .into_iter()
        .filter(|wait| {
            !wait.dropped && wait.deadline == deadline && wait.first_polled_at.is_some()
        });
    let wait = waits.next().expect("the session has a live warm wait");
    assert!(waits.next().is_none(), "one warm wait for {session:?}");
    wait
}

async fn prompt_pair(
    rig: &Rig,
    running: &Running,
    sessions: &[SessionRef; 2],
) -> [WaitRegistration; 2] {
    let first = prompt_and_arm(rig, running, &sessions[0]).await;
    // Each turn gets its own observable timer deadline.
    rig.clock.advance(Duration::from_secs(1)).unwrap();
    let second = prompt_and_arm(rig, running, &sessions[1]).await;
    [first, second]
}

async fn step_to_warm_prompts(rig: &Rig, profiles: &[usize]) {
    let mut listeners = Vec::with_capacity(profiles.len());
    for &index in profiles {
        let path = rig.profile(index).join("prompt.sock");
        let listener = UnixListener::bind(&path).unwrap();
        listeners.push((path, listener));
    }
    rig.clock.advance(PAST_WARM_DEADLINE).unwrap();
    for (path, listener) in listeners {
        let warm = fixture_barrier(&listener).await;
        fs::remove_file(path).unwrap();
        release_fixture(warm).await;
    }
}

fn assert_schedule_target(running: &Running, session: &SessionRef) {
    let supervisor = running.host.provider_supervisor_for_test().unwrap();
    assert!(
        supervisor
            .schedule_targets_for_test(session.session_id.clone())
            .contains(session),
        "the live peer keeps the endpoint in schedule candidates"
    );
}

async fn profile_auth_fence(rig: &Rig, index: usize) -> AuthFence {
    let registry = AsyncSqliteStateStore::open(&provider_proxy_database_path(rig.path()))
        .await
        .unwrap();
    let account = AntigravityAccountId::try_from(rig.accounts[index]).unwrap();
    let fence = registry.read_auth_fence(account).await.unwrap();
    registry.close().await.unwrap();
    fence
}

async fn change_profile_sign_in(rig: &Rig, index: usize, result: ReauthResult) {
    let registry = AsyncSqliteStateStore::open(&provider_proxy_database_path(rig.path()))
        .await
        .unwrap();
    let account = AntigravityAccountId::try_from(rig.accounts[index]).unwrap();
    let home = rig.profile(index);
    let lock =
        codex_router_antigravity_pool::profile_lock::lock_file(rig.path(), rig.accounts[index])
            .unwrap();
    lock.try_lock().unwrap();
    let previous = registry.read_auth_fence(account).await.unwrap();
    let attempt = new_identity(rig.clock.utc_now()).unwrap();
    registry
        .begin_reauth(account, attempt, false, rig.clock.utc_now())
        .await
        .unwrap();
    let pending = registry.read_auth_fence(account).await.unwrap();
    assert_eq!(pending.state, AccountAuthState::Reauthenticating(attempt));
    assert_eq!(pending.revision, previous.revision + 1);
    if result == ReauthResult::Valid {
        let cli = NativeAntigravityCli {
            executable: rig.path().join("agy"),
        };
        let command = cli.login(&home).unwrap();
        let output = tokio::process::Command::from(command)
            .kill_on_drop(true)
            .output()
            .await
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let status = cli.status(&home).await.unwrap().unwrap();
        let account_record = registry
            .antigravity_accounts()
            .await
            .unwrap()
            .into_iter()
            .find(|record| record.account_id == account)
            .unwrap();
        assert!(
            EnrolledPrincipal::from_status(&status).unwrap() == account_record.principal,
            "the fixture login restored the enrolled principal"
        );
    }
    registry
        .finish_reauth(account, attempt, result, rig.clock.utc_now())
        .await
        .unwrap();
    assert_eq!(
        registry.read_auth_fence(account).await.unwrap().revision,
        pending.revision + 1
    );
    registry.close().await.unwrap();
}

#[tokio::test]
async fn multi_account_antigravity_warms_both_account_1_and_account_2_over_real_acp() {
    let rig = Rig::new().await;
    let running = rig.start_with_cache_warming().await;
    let sessions = create_pair(&rig, &running).await;
    prompt_pair(&rig, &running, &sessions).await;

    for index in 0..2 {
        assert_warm_receipts(&rig, index, None);
    }
    step_to_warm_prompts(&rig, &[0, 1]).await;
    running.host.shutdown().await.unwrap();

    for (index, session) in sessions.iter().enumerate() {
        assert_prompt_affinity(&rig, index, session, 2);
        assert_warm_receipts(&rig, index, Some(session));
        assert_eq!(child_pids(&rig, index).len(), 1);
    }
}

#[tokio::test]
async fn account_replacement_and_exit_flush_unloaded_keep_schedules_and_resume_warming() {
    let rig = Rig::new().await;
    let running = rig.start_with_cache_warming().await;
    let [first, second] = create_pair(&rig, &running).await;
    // Trigger replacement through other pins so the timed sessions stay unloaded
    // until their next real prompts exercise the previously-live restore path.
    let replacement_triggers = create_pair(&rig, &running).await;
    let [first_wait, second_wait] =
        prompt_pair(&rig, &running, &[first.clone(), second.clone()]).await;
    let original = [child_pids(&rig, 0), child_pids(&rig, 1)];
    let supervisor = running.host.provider_supervisor_for_test().unwrap();
    assert_schedule_target(&running, &second);

    kill_and_observe(&rig, &running, 0).await;
    assert_schedule_target(&running, &second);
    rig.clock.wait_until_dropped(first_wait.id).await;
    assert_eq!(supervisor.provider_cache_warm_model_for_test(&first), None);
    reauthenticate(&rig, 0).await;
    running.load(&replacement_triggers[0]).await;
    assert_schedule_target(&running, &second);

    reauthenticate(&rig, 1).await;
    let load_barrier = rig.profile(1).join("after.sock");
    let listener = UnixListener::bind(&load_barrier).unwrap();
    let inspect_replacement = async {
        // This load is already on the new process, but its reply has not installed settings.
        let held = fixture_barrier(&listener).await;
        assert_schedule_target(&running, &first);
        rig.clock.wait_until_dropped(second_wait.id).await;
        assert_eq!(supervisor.provider_cache_warm_model_for_test(&second), None);
        fs::remove_file(&load_barrier).unwrap();
        release_fixture(held).await;
    };
    tokio::join!(running.load(&replacement_triggers[1]), inspect_replacement);

    let replacements = [child_pids(&rig, 0), child_pids(&rig, 1)];
    for index in 0..2 {
        assert_eq!(original[index].len(), 1);
        assert_eq!(replacements[index].len(), 2);
        assert_eq!(original[index][0], replacements[index][0]);
        assert_ne!(replacements[index][0], replacements[index][1]);
    }
    rig.clock.advance(PAST_WARM_DEADLINE).unwrap();
    let _availability = availability(&running).await;
    for (index, process_receipts) in replacements.iter().enumerate() {
        assert_warm_receipts(&rig, index, None);
        assert_eq!(&child_pids(&rig, index), process_receipts);
    }
    assert_eq!(supervisor.provider_cache_warm_model_for_test(&first), None);
    assert_eq!(supervisor.provider_cache_warm_model_for_test(&second), None);

    let sessions = [first, second];
    prompt_pair(&rig, &running, &sessions).await;
    step_to_warm_prompts(&rig, &[0, 1]).await;
    drop(supervisor);
    running.host.shutdown().await.unwrap();

    for (index, session) in sessions.iter().enumerate() {
        assert_prompt_affinity(&rig, index, session, 3);
        assert_warm_receipts(&rig, index, Some(session));
        assert_eq!(child_pids(&rig, index), replacements[index]);
    }
}

#[tokio::test]
async fn boot_retired_account_revives_pinned_session_after_login_and_warms() {
    let rig = Rig::new().await;
    let running = rig.start_with_cache_warming().await;
    let [_first, second] = create_pair(&rig, &running).await;
    let stopped_second = child_pids(&rig, 1);
    running.host.shutdown().await.unwrap();

    fs::remove_file(rig.profile(1).join("principal")).unwrap();
    change_profile_sign_in(&rig, 1, ReauthResult::NeedsSignIn).await;
    let boot_fence = profile_auth_fence(&rig, 1).await;
    assert_eq!(boot_fence.state, AccountAuthState::NeedsSignIn);

    let rebooted = rig.start_with_cache_warming().await;
    let supervisor = rebooted.host.provider_supervisor_for_test().unwrap();
    let pool = supervisor
        .antigravity_pool_for_test(&rebooted.endpoint)
        .unwrap();
    assert!(!pool.runtime_retired(rig.accounts[0]));
    assert!(pool.runtime_retired(rig.accounts[1]));
    assert_eq!(child_pids(&rig, 1), stopped_second);
    assert!(matches!(
        availability(&rebooted).await,
        EndpointAvailability::Available { .. }
    ));
    assert_eq!(
        profile_auth_fence(&rig, 1).await.revision,
        boot_fence.revision
    );

    fs::write(rig.profile(1).join("next"), "second").unwrap();
    change_profile_sign_in(&rig, 1, ReauthResult::Valid).await;
    let repaired = profile_auth_fence(&rig, 1).await;
    assert_eq!(repaired.state, AccountAuthState::Valid);
    assert!(repaired.revision > boot_fence.revision);
    assert!(pool.runtime_retired(rig.accounts[1]));
    assert_eq!(child_pids(&rig, 1), stopped_second);

    rebooted.load(&second).await;
    let revived = child_pids(&rig, 1);
    assert_eq!(revived.len(), stopped_second.len() + 1);
    assert_ne!(revived.last(), stopped_second.last());
    assert_eq!(
        pool.passive_live_door(rig.accounts[1]).unwrap().0,
        repaired.revision
    );
    prompt_and_arm(&rig, &rebooted, &second).await;
    step_to_warm_prompts(&rig, &[1]).await;
    drop(supervisor);
    rebooted.host.shutdown().await.unwrap();

    assert_warm_receipts(&rig, 0, None);
    assert!(prompt_receipts(&rig, 0).is_empty());
    assert_prompt_affinity(&rig, 1, &second, 2);
    assert_warm_receipts(&rig, 1, Some(&second));
    assert_eq!(child_pids(&rig, 1), revived);
}

#[tokio::test]
async fn acp_wire_usage_stops_on_a_miss_and_caps_a_hit_chain() {
    use switchboard_session_store::WarmStop;
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "../../../acp-client-runtime/src/owner_wire/agy_acp_usage_fixture.json"
    ))
    .unwrap();
    for (turn, count, reason) in [
        (0, 3, WarmStop::PingBudgetExhausted),
        (1, 1, WarmStop::CacheMissed),
    ] {
        let rig = Rig::new().await;
        fs::write(
            rig.profile(0).join("warm-usage.json"),
            fixture["turns"][turn]["acpPromptResult"]["usage"].to_string(),
        )
        .unwrap();
        let running = rig.start_with_cache_warming().await;
        let session = create_on(&rig, &running, 0).await;
        prompt_and_arm(&rig, &running, &session).await;
        for index in 1..=count {
            step_to_warm_prompts(&rig, &[0]).await;
            if index < count {
                rig.clock
                    .not_due_check_now(
                        rig.clock
                            .monotonic_now()
                            .checked_add(WARM_INTERVAL)
                            .unwrap(),
                    )
                    .await;
                running.host.until_session_log_idle_for_test().await;
            }
        }
        let mut store = rig.store().await;
        let deadline = rig.clock.monotonic_now().after(WARM_INTERVAL);
        let mut observed = None;
        for _ in 0..4096 {
            assert!(
                !rig.clock.has_not_due_check_now(deadline),
                "ACP rearmed a ping after expected {reason:?} at ping {count}"
            );
            assert!(
                prompt_receipts(&rig, 0)
                    .iter()
                    .filter(|r| r.text == WARM_TEXT)
                    .count()
                    <= usize::try_from(count).unwrap(),
                "ACP sent an extra ping after expected {reason:?}"
            );
            if let Some(progress) = store.warm_progress(&session).await.unwrap()
                && let Some(stopped) = progress.stopped
            {
                observed = Some(stopped);
                assert_eq!(progress.pings_sent, count);
                break;
            }
            tokio::task::yield_now().await;
        }
        assert_eq!(
            observed,
            Some(reason),
            "ACP failed to persist stop at ping {count}"
        );
        store.close().await.unwrap();
        rig.clock.advance(WARM_INTERVAL).unwrap();
        running.host.shutdown().await.unwrap();
        assert_eq!(
            prompt_receipts(&rig, 0)
                .iter()
                .filter(|r| r.text == WARM_TEXT)
                .count(),
            usize::try_from(count).unwrap()
        );
    }
}
