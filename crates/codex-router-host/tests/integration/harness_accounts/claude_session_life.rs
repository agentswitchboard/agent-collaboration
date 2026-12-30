//! A managed Claude session from its ordinary create to its ordinary close, across
//! failover, a worker crash and a Host restart: the load it holds, where it may run,
//! and who hears about it when the accounts run out.
#![deny(clippy::wildcard_enum_match_arm)]
use super::claude_startup::*;
use super::*;
use collaboration_protocol::{
    ConversationCancelRequest, ConversationCloseRequest, ConversationLoadRequest,
    ConversationOperationQueueState, EndpointAvailability, OperationId, ProviderOperationEffect,
    ProviderOperationStage,
};
use router_clock::RuntimeClock;

type Target = collaboration_protocol::SessionRef;

/// Two profiles of one owner.
pub(super) fn pair() -> (AccountProfile, AccountProfile) {
    let first = claude_profile(3, owner());
    let mut second = claude_profile(4, owner());
    second.created_at_ms = 2;
    second.updated_at_ms = 2;
    (first, second)
}

pub(super) fn active(boot: &Boot, profile: &AccountProfile) -> u32 {
    let accounts = boot.runtime.harness_accounts().unwrap();
    let load = accounts.controller().load_snapshot_for(profile.profile_id);
    load.unwrap().active_sessions
}

pub(super) async fn set_status(boot: &Boot, profile: &AccountProfile, status: ProfileAdminStatus) {
    let accounts = boot.runtime.harness_accounts().unwrap();
    accounts
        .controller()
        .set_admin_status(profile.profile_id, status)
        .await
        .unwrap();
}

/// Create on `profile` by closing `other` while the create selects.
pub(super) async fn create_on(
    boot: &Boot,
    profile: &AccountProfile,
    other: &AccountProfile,
    creator: ProviderIdentity,
) -> (Target, SessionRef) {
    set_status(boot, other, ProfileAdminStatus::Disabled).await;
    let created = create_claude_session_by(boot, creator).await;
    set_status(boot, other, ProfileAdminStatus::Enabled).await;
    let accounts = boot.runtime.harness_accounts().unwrap();
    assert_eq!(
        accounts.pinned_profile_for_test(&created.1).await,
        Some(profile.profile_id)
    );
    created
}

/// The process ids of every worker ever started under `profile`.
pub(super) fn starts(boot: &Boot, profile: &AccountProfile) -> Vec<String> {
    written_under(boot, profile, "starts")
}

pub(super) async fn load(boot: &Boot, target: &Target) -> Result<(), String> {
    load_from(&boot.client, &boot.root, target).await
}

/// What the sessions of `profile` were told, in the order in which they were told.
fn prompts_under(boot: &Boot, profile: &AccountProfile) -> Vec<String> {
    let prompts = boot
        .root
        .join("accounts/claude")
        .join(String::from(profile.profile_id))
        .join("config/prompts");
    std::fs::read_to_string(prompts)
        .unwrap_or_default()
        .lines()
        .map(|line| {
            let prompt: serde_json::Value = serde_json::from_str(line).unwrap();
            prompt
                .get("text")
                .and_then(serde_json::Value::as_str)
                .unwrap()
                .to_owned()
        })
        .collect()
}

pub(super) async fn load_from(
    client: &collaboration_client::CollaborationClient,
    root: &std::path::Path,
    target: &Target,
) -> Result<(), String> {
    let loaded = crate::provider_conversation_submission::submit_provider_load(
        client,
        ConversationLoadRequest {
            operation_id: OperationId::generate(),
            target: target.clone(),
            generation: None,
            working_directory: root.to_str().unwrap().to_owned().try_into().unwrap(),
            requested_by: human(),
            approver: human(),
            requested_policy: ProviderRequestedPolicy {
                access: RouterAccess::WriteRestricted,
            },
        },
    )
    .await;
    loaded.map(|_| ()).map_err(|error| format!("{error:?}"))
}

pub(super) async fn close(boot: &Boot, target: &Target) {
    let operation_id = OperationId::generate();
    boot.client
        .close_provider_conversation(ConversationCloseRequest {
            operation_id: operation_id.clone(),
            target: target.clone(),
            generation: None,
            requested_by: human(),
            approver: human(),
        })
        .await
        .unwrap();
}

/// What the Host logs while the returned guard lives.
fn captured_log() -> (
    tracing::subscriber::DefaultGuard,
    Arc<std::sync::Mutex<Vec<u8>>>,
) {
    #[derive(Clone)]
    struct Capture(Arc<std::sync::Mutex<Vec<u8>>>);
    impl std::io::Write for Capture {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            let mut log = self
                .0
                .lock()
                .map_err(|_| std::io::Error::other("poisoned"))?;
            log.extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let log = Arc::new(std::sync::Mutex::new(Vec::new()));
    let capture = Capture(log.clone());
    let guard = tracing::subscriber::set_default(
        tracing_subscriber::fmt()
            .with_max_level(tracing::Level::INFO)
            .with_ansi(false)
            .with_writer(move || capture.clone())
            .finish(),
    );
    (guard, log)
}
fn logged(log: &std::sync::Mutex<Vec<u8>>, message: &str) -> Vec<String> {
    String::from_utf8_lossy(&log.lock().unwrap())
        .lines()
        .filter(|line| line.contains(message))
        .map(str::to_owned)
        .collect()
}

/// A create that moves past an exhausted profile reports the failover, and the
/// session counts as active on its own profile from create to close.
#[tokio::test]
async fn an_ordinary_session_is_active_load_from_its_create_to_its_close() {
    let (_logging, log) = captured_log();
    let (first, second) = pair();
    let boot = boot(
        true,
        &[first.clone(), second.clone()],
        Some(owner()),
        Agent::RejectsUsage,
    )
    .await;
    let accounts = boot.runtime.harness_accounts().unwrap();
    let (one, _) = create_on(&boot, &first, &second, human()).await;
    assert_eq!((active(&boot, &first), active(&boot, &second)), (1, 0));
    prompt_and_wait(&boot, &one, &first).await;
    wait_until_blocked(accounts, first.profile_id).await;
    assert!(logged(&log, "account failover").is_empty());

    let (two, session) = create_claude_session(&boot).await;
    assert_eq!(
        accounts.pinned_profile_for_test(&session).await,
        Some(second.profile_id)
    );
    let failovers = logged(&log, "account failover");
    let [failover]: &[String; 1] = failovers.as_slice().try_into().unwrap();
    for id in [first.profile_id, second.profile_id] {
        assert!(failover.contains(&String::from(id)), "{failover}");
    }
    assert_eq!((active(&boot, &first), active(&boot, &second)), (1, 1));
    // The five-minute history forgets; a live session does not.
    boot.clock.advance(Duration::from_secs(600)).unwrap();
    assert_eq!((active(&boot, &first), active(&boot, &second)), (1, 1));

    close(&boot, &two).await;
    wait_for_account_state(
        "the closed session to leave the second profile's active load",
        async || active(&boot, &second) == 0,
    )
    .await;
    assert_eq!(active(&boot, &first), 1);
    boot.runtime.shutdown().await.unwrap();
}

/// The endpoint's only worker is killed. The next prompt brings its session back on a fresh
/// worker of the same profile, and is sent there.
#[tokio::test]
async fn a_prompt_restores_a_session_its_crashed_worker_lost() {
    let profile = claude_profile(3, owner());
    let boot = boot(
        true,
        std::slice::from_ref(&profile),
        Some(owner()),
        Agent::RejectsUsage,
    )
    .await;
    let accounts = boot.runtime.harness_accounts().unwrap();
    let (target, session) = create_claude_session(&boot).await;
    assert_eq!(active(&boot, &profile), 1);
    let [pid] = starts(&boot, &profile).try_into().unwrap();
    let killed = std::process::Command::new("/bin/kill")
        .args(["-KILL", &pid])
        .status()
        .unwrap();
    assert!(killed.success());
    let crashed = async || {
        matches!(
            accounts.claude_door_state(profile.profile_id).unwrap(),
            Some(claude_account_adapter::RuntimeState::Unhealthy { .. })
        )
    };
    wait_for_account_state("the Claude worker's status to change to Unhealthy", crashed).await;
    assert_eq!(active(&boot, &profile), 0);
    // One dead worker does not take the endpoint with it.
    let endpoints = boot.client.list_endpoints().await.unwrap().endpoints;
    let endpoint = endpoints
        .into_iter()
        .find(|endpoint| endpoint.endpoint == target.endpoint)
        .unwrap();
    assert!(matches!(
        endpoint.availability,
        EndpointAvailability::Available { .. }
    ));
    boot.clock.advance(Duration::from_secs(1)).unwrap();
    assert_eq!(starts(&boot, &profile).len(), 1);
    assert!(turns_under(&boot, &profile).is_empty());

    prompt_and_wait(&boot, &target, &profile).await;
    assert_eq!(starts(&boot, &profile).len(), 2);
    assert_eq!(active(&boot, &profile), 1);
    assert_eq!(
        accounts.pinned_profile_for_test(&session).await,
        Some(profile.profile_id)
    );
    boot.runtime.shutdown().await.unwrap();
}

/// An administrator closing a profile stops its live session, and after a Host
/// restart neither a prompt nor a load reaches it or starts its worker. Reopened,
/// the session loads where it was pinned.
#[tokio::test]
async fn a_closed_profile_serves_its_pinned_session_neither_live_nor_after_a_restart() {
    for (closed, reason) in [
        (
            ProfileAdminStatus::Disabled,
            "was switched off by its owner",
        ),
        (ProfileAdminStatus::Retired, "was removed by its owner"),
    ] {
        let (first, second) = pair();
        let both = [first.clone(), second.clone()];
        let live = boot(true, &both, Some(owner()), Agent::RejectsUsage).await;
        let (target, _) = create_on(&live, &first, &second, human()).await;
        set_status(&live, &first, closed).await;
        assert!(!try_prompt(&live, &target).await, "{closed:?}");
        assert!(load(&live, &target).await.is_err(), "{closed:?}");
        assert!(turns_under(&live, &first).is_empty());
        let home = live.stop().await;

        let cold = boot_in(home, true, &[], Some(owner()), Agent::RejectsUsage).await;
        assert!(cold.available);
        assert_eq!(starts(&cold, &second).len(), 0, "no session needs it");
        assert!(!try_prompt(&cold, &target).await, "{closed:?}");
        let refused = load(&cold, &target).await.unwrap_err();
        assert!(refused.contains(reason), "{refused}");
        assert!(refused.contains("The session stays with it."), "{refused}");
        assert_eq!(starts(&cold, &first).len(), 1, "{closed:?}");
        assert_eq!(active(&cold, &first), 0);
        assert!(turns_under(&cold, &first).is_empty());

        set_status(&cold, &first, ProfileAdminStatus::Enabled).await;
        load(&cold, &target).await.unwrap();
        assert_eq!(active(&cold, &first), 1);
        prompt_and_wait(&cold, &target, &first).await;
        cold.runtime.shutdown().await.unwrap();
    }
}

/// Prompts that come while a managed session loads: a managed worker takes nothing for a
/// session before its load is confirmed, so each prompt is told that it waits. One of them is
/// cancelled then; the others are sent in order, on one load.
#[tokio::test]
async fn prompts_wait_for_one_load_of_a_managed_session_and_a_cancel_is_answered_truly() {
    one_of_three_waiting_prompts_is_cancelled(1).await;
}

/// The one that asked for the load. The worker still takes nothing before that load is
/// confirmed, so the next prompt waits for all of it.
#[tokio::test]
async fn a_cancel_of_the_first_prompt_leaves_the_load_of_a_managed_session_to_the_next() {
    one_of_three_waiting_prompts_is_cancelled(0).await;
}

async fn one_of_three_waiting_prompts_is_cancelled(cancelled_one: usize) {
    let profile = claude_profile(3, owner());
    let profiles = std::slice::from_ref(&profile);
    let first_run = boot(true, profiles, Some(owner()), Agent::HoldsLoads).await;
    let (target, _) = create_claude_session(&first_run).await;
    let home = first_run.stop().await;
    let boot = boot_in(home, true, &[], Some(owner()), Agent::HoldsLoads).await;
    let loads = boot.root.join(HELD_LOADS);
    let prompt = |text: &'static str| {
        let operation_id = OperationId::generate();
        let request = collaboration_protocol::ConversationPromptRequest {
            operation_id: operation_id.clone(),
            target: target.clone(),
            generation: None,
            requested_by: human(),
            approver: human(),
            prompt: collaboration_protocol::MessageContent::HumanUser {
                text: text.to_owned().try_into().unwrap(),
            },
            delivery: collaboration_protocol::MessageDelivery::Queue,
            input_id: None,
        };
        let client = boot.client.clone();
        tokio::spawn(async move {
            crate::provider_conversation_submission::submit_provider_prompt(&client, request).await
        });
        operation_id
    };
    let show = async |operation_id: &OperationId| {
        let request = collaboration_protocol::ConversationOperationShowRequest {
            operation_id: operation_id.clone(),
        };
        boot.client
            .show_provider_conversation_operation(request)
            .await
    };
    let mut waiting = Vec::new();
    let texts = ["first", "second", "third"];
    for text in texts {
        let operation = prompt(text);
        wait_for_account_state("the prompt to be on record", async || {
            show(&operation).await.is_ok()
        })
        .await;
        waiting.push(operation);
    }
    wait_for_account_state("the program to be asked for the load", async || {
        loads.exists()
    })
    .await;
    for operation in &waiting {
        let shown = show(operation).await.unwrap();
        assert_eq!(shown.stage, ProviderOperationStage::Admitted, "{shown:?}");
        assert_eq!(
            shown.queue_state,
            Some(ConversationOperationQueueState::QUEUED)
        );
    }

    let revoked = waiting.remove(cancelled_one);
    let cancel = OperationId::generate();
    crate::provider_conversation_submission::submit_provider_cancel(
        &boot.client,
        ConversationCancelRequest {
            operation_id: cancel.clone(),
            target_operation_id: revoked.clone(),
            target: target.clone(),
            generation: None,
            requested_by: human(),
            approver: human(),
        },
    )
    .await
    .unwrap();
    let end = async |operation_id: &OperationId| {
        let request = collaboration_protocol::ConversationOperationWaitRequest {
            operation_id: operation_id.clone(),
            timeout_seconds: 30.try_into().unwrap(),
        };
        boot.client
            .wait_for_provider_conversation_operation(request)
            .await
    };
    let cancelled = end(&cancel).await.unwrap();
    assert_eq!(cancelled.operation.effect, ProviderOperationEffect::Applied);
    let refused = end(&revoked).await.unwrap_err();
    let refused = refused.conversation_failure().unwrap();
    assert_eq!(refused.effect, ProviderOperationEffect::None);
    assert_eq!(String::from(refused.message), "cancelled before sending");
    assert!(turns_under(&boot, &profile).is_empty());

    node_test_fixture::release_fixture(&loads, ".release").unwrap();
    for operation in &waiting {
        let sent = end(operation).await.unwrap();
        assert_eq!(sent.operation.stage, ProviderOperationStage::Terminal);
        assert_eq!(sent.operation.effect, ProviderOperationEffect::Applied);
    }
    assert_eq!(std::fs::read_to_string(&loads).unwrap(), "load\n");
    let told: Vec<String> = prompts_under(&boot, &profile);
    let mut expected = texts.to_vec();
    expected.remove(cancelled_one);
    assert_eq!(told, expected);
    boot.runtime.shutdown().await.unwrap();
}

/// The closed delegate is excluded. Both parents still have their own live pins.
#[tokio::test]
async fn a_closed_delegate_is_excluded_but_each_active_parent_hears_once() {
    let (_logging, log) = captured_log();
    let (first, second) = pair();
    let boot = boot(
        true,
        &[first.clone(), second.clone()],
        Some(owner()),
        Agent::RejectsUsage,
    )
    .await;
    let accounts = boot.runtime.harness_accounts().unwrap();
    let (parent_one, _) = create_on(&boot, &second, &first, human()).await;
    let (parent_two, _) = create_on(&boot, &second, &first, human()).await;
    let by = |parent: &Target| ProviderIdentity::Session(parent.clone());
    let (closed, _) = create_on(&boot, &first, &second, by(&parent_one)).await;
    let (working, _) = create_on(&boot, &second, &first, by(&parent_two)).await;
    assert_eq!((active(&boot, &first), active(&boot, &second)), (1, 3));
    close(&boot, &closed).await;
    wait_for_account_state(
        "the closed delegate to leave the first profile's active load",
        async || active(&boot, &first) == 0,
    )
    .await;

    let (other, _) = create_on(&boot, &first, &second, human()).await;
    prompt_and_wait(&boot, &other, &first).await;
    wait_until_blocked(accounts, first.profile_id).await;
    prompt_and_wait(&boot, &working, &second).await;
    let told = || prompts_to(&boot, &second, &parent_two);
    wait_for_account_state(
        "the working delegate's parent to receive the exhaustion notice",
        async || !told().is_empty(),
    )
    .await;

    // Rejected again in the same episode, the report still reaches the controller.
    boot.clock.advance(Duration::from_millis(1)).unwrap();
    let now_ms = boot.clock.utc_now().timestamp_millis();
    prompt_and_wait(&boot, &working, &second).await;
    let observed = async || {
        let health = accounts.controller().quota_health(second.profile_id);
        health.unwrap().is_some_and(|h| h.observed_at_ms == now_ms)
    };
    wait_for_account_state(
        "the repeated rejection at the new observation time",
        observed,
    )
    .await;

    let [notice] = told().try_into().unwrap();
    assert!(notice.contains("earliest_reset_at_ms=201000"), "{notice}");
    assert!(prompts_to(&boot, &first, &closed).is_empty());
    assert!(!notice.contains(&String::from(closed.session_id.clone())));
    assert!(notice.contains(&String::from(working.session_id.clone())));
    assert_eq!(prompts_to(&boot, &second, &parent_one), [notice]);
    assert_eq!(
        prompts_to(&boot, &second, &working)
            .iter()
            .filter(|body| body.starts_with("All accounts exhausted"))
            .count(),
        1
    );
    // The two parents, the working delegate and the human's session: not the closed one.
    // A busy worker can force a retry. Every attempt must refer to this one episode.
    let attempts = logged(&log, "account pool exhausted");
    let episodes: std::collections::BTreeSet<_> = attempts
        .iter()
        .map(|line| {
            assert!(line.contains("affected_sessions=4"), "{line}");
            line.split_whitespace()
                .find(|field| field.starts_with("episode_id="))
                .unwrap()
        })
        .collect();
    assert_eq!(episodes.len(), 1, "{attempts:?}");
    boot.runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn paid_usage_from_acp_payload_stops_the_next_prompt_before_the_worker() {
    let profile = claude_profile(9, owner());
    let live = boot(
        true,
        std::slice::from_ref(&profile),
        Some(owner()),
        Agent::RejectsUsage,
    )
    .await;
    let (target, session) = create_claude_session(&live).await;
    let accounts = live.runtime.harness_accounts().expect("account runtime");
    for payload in [
        r#"{"_meta":{"_claude/rateLimit":{"status":"rejected","rateLimitType":"overage"}}}"#,
        r#"{"_meta":{"_claude/rateLimit":{"status":"allowed","isUsingOverage":true,"rateLimitType":"five_hour"}}}"#,
    ] {
        accounts
            .observe_claude_usage_update(&owner(), &session, payload)
            .await
            .expect("usage accepted");
    }
    assert!(!try_prompt(&live, &target).await);
    assert!(turns_under(&live, &profile).is_empty());
    accounts
        .set_credit_usage_policy(
            profile.profile_id,
            switchboard_account_contracts::CreditUsagePolicy::Allow,
        )
        .await
        .expect("allow credits");
    prompt_and_wait(&live, &target, &profile).await;
    live.runtime.shutdown().await.expect("shutdown");
}

#[tokio::test]
async fn managed_claude_auth_required_reaches_the_agent_and_stays_on_the_page() {
    let profile = claude_profile(3, owner());
    let live = boot(
        true,
        std::slice::from_ref(&profile),
        Some(owner()),
        Agent::History,
    )
    .await;
    let (target, _) = create_claude_session(&live).await;
    std::fs::write(live.root.join("refused-login"), []).unwrap();
    let check = |message: String| {
        assert!(
            message.contains("claude-3")
                && message.contains("sign in again")
                && message.contains("Harnesses & accounts"),
            "{message}"
        );
        for private in [
            "private-provider-text",
            "proxy-canary",
            "exhausted",
            &String::from(profile.profile_id),
        ] {
            assert!(!message.contains(private));
        }
    };
    check(prompt_result(&live, &target).await.unwrap_err());
    std::fs::remove_file(live.root.join("refused-login")).unwrap();
    check(try_create_target(&live, human()).await.unwrap_err());
    check(load(&live, &target).await.unwrap_err());
    check(prompt_result(&live, &target).await.unwrap_err());
    let status = live
        .runtime
        .harness_accounts()
        .unwrap()
        .pool_status_snapshot(&claude_scope(&live, &owner()), &owner(), None)
        .await
        .unwrap();
    assert_eq!(
        status.profiles[0].principal_state_tag,
        ProfilePrincipalStateTag::ReauthRequired
    );
    live.stop().await;
}

async fn save_new_login(boot: &Boot, profile: &AccountProfile) {
    let controller = boot.runtime.harness_accounts().unwrap().controller();
    controller.store().save_profile(profile).await.unwrap();
    controller.sign_in_saved(profile).await;
}

#[tokio::test]
async fn managed_claude_same_worker_can_lose_its_login_again_after_a_save() {
    let (_capture, log) = captured_log();
    let profile = claude_profile(3, owner());
    let live = boot(
        true,
        std::slice::from_ref(&profile),
        Some(owner()),
        Agent::History,
    )
    .await;
    let (target, _) = create_claude_session(&live).await;
    let refused = live.root.join("refused-login");
    for loss in 1..=2 {
        std::fs::write(&refused, []).unwrap();
        let message = prompt_result(&live, &target).await.unwrap_err();
        assert!(
            message.contains("claude-3") && message.contains("sign in again"),
            "{message}"
        );
        assert_eq!(logged(&log, "account hook: AccountNeedsSignIn").len(), loss);
        if loss == 1 {
            std::fs::remove_file(&refused).unwrap();
            save_new_login(&live, &profile).await;
            prompt_and_wait(&live, &target, &profile).await;
        }
    }
    assert_eq!(logged(&log, "account hook: AccountSignedIn").len(), 1);
    // The program that told its capabilities, and the one worker.
    assert_eq!(super::older_sessions::launches(&live.root).len(), 2);
    live.stop().await;
}

#[tokio::test]
async fn managed_claude_late_refusal_cannot_invalidate_the_new_login() {
    let (_capture, log) = captured_log();
    let profile = claude_profile(3, owner());
    let live = boot(
        true,
        std::slice::from_ref(&profile),
        Some(owner()),
        Agent::History,
    )
    .await;
    let (target, _) = create_claude_session(&live).await;
    std::fs::write(live.root.join("refused-login"), []).unwrap();
    std::fs::write(live.root.join("hold-refusal"), []).unwrap();
    let mut pending = Box::pin(prompt_result(&live, &target));
    tokio::select! {
        early=&mut pending=>panic!("prompt settled before the fixture released it: {early:?}"),
        ()=wait_for_account_state("the worker to receive the old prompt", async ||live.root.join("refusal-started").is_file())=>{}
    }
    save_new_login(&live, &profile).await;
    std::fs::remove_file(live.root.join("refused-login")).unwrap();
    std::fs::write(live.root.join("release-refusal"), []).unwrap();
    let refusal = pending.await.unwrap_err();
    assert!(
        refusal.contains("provider authentication is required")
            && !refusal.contains("sign in again"),
        "{refusal}"
    );
    prompt_and_wait(&live, &target, &profile).await;
    assert!(logged(&log, "account hook:").is_empty());
    // The program that told its capabilities, and the one worker.
    assert_eq!(super::older_sessions::launches(&live.root).len(), 2);
    live.stop().await;
}

#[tokio::test]
async fn managed_claude_recovery_preserves_logins_on_a_fresh_database_and_after_a_saved_row() {
    use std::{
        fs,
        os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    };
    let home = HostHome::new();
    let (first, second) = pair();
    let roots = [&first, &second].map(|profile| {
        let dir = home
            .root
            .join("accounts/claude")
            .join(String::from(profile.profile_id));
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir.join("config"))
            .unwrap();
        fs::write(dir.join("config/login"), profile.label.as_str()).unwrap();
        dir
    });
    let database = home.root.join(HARNESS_ACCOUNTS_DATABASE);
    assert!(!database.exists());
    let empty = boot_in(home, true, &[], Some(owner()), Agent::Starts).await;
    assert!(empty.available);
    let home = empty.stop().await;
    assert!(database.is_file());
    for (dir, label) in roots.iter().zip(["claude-3", "claude-4"]) {
        assert_eq!(
            fs::read_dir(dir).unwrap().count(),
            1,
            "unexpected recovery lock"
        );
        assert_eq!(fs::read_dir(dir.join("config")).unwrap().count(), 1);
        assert_eq!(
            fs::read(dir.join("config/login")).unwrap(),
            label.as_bytes()
        );
    }

    // Recreate the on-disk state of a save interrupted before marker removal.
    let marker = roots[0].join("sign-in-unsaved");
    fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&marker)
        .unwrap();
    let saved = boot_in(home, true, &[first], Some(owner()), Agent::Starts).await;
    assert!(saved.available);
    assert!(!marker.exists());
    for (dir, label) in roots.iter().zip(["claude-3", "claude-4"]) {
        assert_eq!(
            fs::read(dir.join("config/login")).unwrap(),
            label.as_bytes()
        );
    }
    saved.stop().await;
}

#[tokio::test]
async fn a_credit_blocked_session_starts_no_notice_turn_and_its_human_gets_time_left() {
    let (_guard, log) = captured_log();
    let profile = claude_profile(9, owner());
    let boot = boot(
        true,
        std::slice::from_ref(&profile),
        Some(owner()),
        Agent::RejectsUsage,
    )
    .await;
    let (_, session) = create_claude_session(&boot).await;
    let accounts = boot.runtime.harness_accounts().unwrap();
    accounts.observe_claude_usage_update(&owner(),&session,
        r#"{"_meta":{"_claude/rateLimit":{"status":"allowed","isUsingOverage":true,"rateLimitType":"five_hour","resetsAt":201}}}"#
    ).await.unwrap();
    let suppressed = logged(&log, "suppressed direct account notice");
    assert!(
        suppressed
            .iter()
            .any(|line| line.contains("CreditsBlockedByPolicy")),
        "{suppressed:?}"
    );
    let [human] = logged(&log, "human session has no available account")
        .try_into()
        .unwrap();
    assert!(
        human.contains("reset=Some(201000)") && human.contains("left=Some(200900)"),
        "{human}"
    );
    assert!(turns_under(&boot, &profile).is_empty());
    boot.stop().await;
}
