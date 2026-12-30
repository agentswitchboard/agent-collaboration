use super::{fixture_root, manual_clock, profile};
use codex_account_adapter::{
    AppServerLifecycleOwner, CodexAccountAdapter, CodexAdapterError as Error, CodexHomeManager,
    CodexRpcTransport, CodexTransportConnector, UnixSocketCodexConnector, build_launch_spec,
};
use futures_util::{SinkExt, StreamExt};
use router_clock::RuntimeClock;
use serde_json::{Value, json};
use std::{ffi::OsString, fs, path::Path, time::Duration};
use switchboard_account_contracts::{
    AccountProfile, AdapterPortError, AuthProbeResult, CeremonyId, DoorEpoch,
    EpochBoundAppServerLiveness, HarnessAccountAdapter, HarnessAuthMethod, LaunchMode,
    OnboardingChallenge, OnboardingMethod,
};
use tokio::net::{UnixListener, UnixStream};
use tokio_tungstenite::{WebSocketStream, accept_async, tungstenite::Message};
use workspace_ids::SessionRef;

/// A login of the account. Without one nobody asks its server anything.
pub(super) fn signed_in(account_folder: &Path) {
    use std::os::unix::fs::OpenOptionsExt as _;
    fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(account_folder.join("auth.json"))
        .unwrap();
}

pub(super) async fn read(socket: &mut WebSocketStream<UnixStream>) -> Value {
    let message = socket.next().await.unwrap().unwrap();
    serde_json::from_slice(&message.into_data()).unwrap()
}
pub(super) async fn send(socket: &mut WebSocketStream<UnixStream>, body: Value) {
    socket.send(Message::text(body.to_string())).await.unwrap();
}
pub(super) async fn initialized(listener: &UnixListener) -> WebSocketStream<UnixStream> {
    let mut socket = accept_async(listener.accept().await.unwrap().0)
        .await
        .unwrap();
    let init = read(&mut socket).await;
    assert_eq!(init["method"], "initialize");
    send(&mut socket, json!({"id":init["id"],"result":{}})).await;
    assert_eq!(read(&mut socket).await["method"], "initialized");
    socket
}

#[tokio::test]
async fn crash_mid_request_and_rebind_fences_every_pin_until_exact_restore() {
    let (_dir, root) = fixture_root();
    let clock = manual_clock();
    let homes = CodexHomeManager::new(root.clone(), root.join("default"));
    let home = homes.prepare_profile_home(&profile(1)).unwrap();
    let sibling = homes.prepare_profile_home(&profile(2)).unwrap();
    let id = home.profile_id;
    let mut owner = AppServerLifecycleOwner::new(clock.clone(), Duration::from_secs(1));
    let connector = UnixSocketCodexConnector::new(clock.clone(), Duration::from_secs(5));
    let mut session = SessionRef {
        machine_id: String::from(id).parse().unwrap(),
        session_id: "first".parse().unwrap(),
    };
    let other = session.clone();
    session.session_id = "second".parse().unwrap();
    let old = owner.start_door(&home).unwrap();
    let sibling_epoch = owner.start_door(&sibling).unwrap();
    let sibling_handle = owner.mark_ready(sibling.profile_id, sibling_epoch).unwrap();
    let listener = UnixListener::bind(&home.socket_path).unwrap();
    let server = async {
        let mut socket = initialized(&listener).await;
        assert_eq!(read(&mut socket).await["method"], "turn/start");
        drop(socket);
    };
    let client = async {
        let mut rpc = connector.connect(&home).await.unwrap();
        let handle = owner.mark_ready(id, old).unwrap();
        assert!(handle.is_alive());
        for pin in [&session, &other] {
            owner.begin_load(pin, id, old).unwrap();
            owner.confirm_load(pin, id, old).unwrap();
            owner.validate_prompt_dispatch(pin, id, old).unwrap();
        }
        assert!(rpc.request("turn/start", json!({})).await.is_err());
        owner.on_door_crashed(id, old).unwrap();
        assert!(!handle.is_alive());
        handle
    };
    let ((), old_handle) = tokio::join!(server, client);
    drop(listener);
    fs::remove_file(&home.socket_path).unwrap();
    clock.advance(Duration::from_secs(2)).unwrap();
    let next = owner.start_door(&home).unwrap();
    assert_eq!(next, old.next().unwrap());
    let listener = UnixListener::bind(&home.socket_path).unwrap();
    let (_server, client) = tokio::join!(initialized(&listener), connector.connect(&home));
    let _rpc = client.unwrap();
    let new_handle = owner.mark_ready(id, next).unwrap();
    assert!(new_handle.is_alive() && sibling_handle.is_alive() && !old_handle.is_alive());
    assert_eq!(old_handle.expected_epoch(), old);
    assert!(owner.on_door_crashed(id, old).is_err());
    assert!(new_handle.is_alive());
    for (target, epoch) in [(id, old), (id, next), (sibling.profile_id, sibling_epoch)] {
        assert!(
            owner
                .validate_prompt_dispatch(&session, target, epoch)
                .is_err()
        );
    }
    // The session belongs to its account: a sibling's server never takes it.
    assert!(
        owner
            .begin_load(&session, sibling.profile_id, sibling_epoch)
            .is_err()
    );
    owner.begin_load(&session, id, next).unwrap();
    owner.confirm_load(&session, id, next).unwrap();
    owner.validate_prompt_dispatch(&session, id, next).unwrap();
    assert!(owner.validate_prompt_dispatch(&other, id, next).is_err());
    assert!(owner.validate_prompt_dispatch(&session, id, old).is_err());
    assert!(
        owner
            .validate_prompt_dispatch(&session, sibling.profile_id, sibling_epoch)
            .is_err()
    );
    drop(owner);
    assert!(!new_handle.is_alive());
}

#[tokio::test]
async fn native_account_ports_negotiate_and_preserve_direct_launch() {
    let (_guard, root) = fixture_root();
    let homes = CodexHomeManager::new(root.clone(), root.join("default"));
    let account = profile(1);
    use switchboard_account_contracts::{
        WorkspaceSkillBundle, WorkspaceSkillFile, WorkspaceSkillSpec,
    };
    use switchboard_workspace_extensions::skill_projection::{
        sync_workspace_bundle, workspace_skill_bundle_digest,
    };
    let good = "019f0000-0000-7000-8000-000000000011".parse().unwrap();
    let bad = "019f0000-0000-7000-8000-000000000012".parse().unwrap();
    let skills = vec![WorkspaceSkillSpec {
        name: "demo".into(),
        relative_files: vec![WorkspaceSkillFile {
            path: "SKILL.md".into(),
            content: "demo".into(),
        }],
    }];
    let bundle = WorkspaceSkillBundle {
        revision: 2,
        expected_digest: workspace_skill_bundle_digest(&skills).unwrap(),
        skills,
    };
    for id in [&good, &bad] {
        sync_workspace_bundle(&root, id, &bundle).unwrap();
    }
    std::fs::write(
        root.join("workspace-plugins")
            .join(bad.as_str())
            .join("manifest.json"),
        "{}",
    )
    .unwrap();
    let results = homes.sync_profile(&account).unwrap().workspaces;
    assert!(results.get(&bad).unwrap().is_err());
    assert_eq!(
        results
            .get(&good)
            .unwrap()
            .as_ref()
            .unwrap()
            .observed_digest
            .as_ref(),
        Some(&bundle.expected_digest)
    );
    let home = homes.prepare_profile_home(&account).unwrap();
    let clock = manual_clock();
    let adapter = CodexAccountAdapter::new(
        homes,
        UnixSocketCodexConnector::new(clock.clone(), Duration::from_secs(3)),
        clock.clone(),
        "codex".into(),
        false,
        Duration::from_secs(600),
    );
    assert!(adapter.policy().supports_extension_projection);
    let epoch = DoorEpoch::initial().next().unwrap();
    let owner_person_id = &account.owner_person_id;
    let stranger = String::from(profile(2).profile_id).parse().unwrap();
    assert!(matches!(
        adapter
            .launch_spec(&account, &stranger, epoch, LaunchMode::Create)
            .await,
        Err(AdapterPortError::NotSupported)
    ));
    let spec = adapter
        .launch_spec(&account, owner_person_id, epoch, LaunchMode::Create)
        .await
        .unwrap();
    let mut expected: Vec<OsString> = Vec::new();
    for setting in codex_native_integration::router_permission_profile_overrides() {
        assert!(
            !setting.contains("model_provider")
                && !setting.contains("base_url")
                && !setting.contains("127.0.0.1")
        );
        expected.extend(["-c".into(), setting.into()]);
    }
    expected.extend([
        "-c".into(),
        r#"cli_auth_credentials_store="file""#.into(),
        "app-server".into(),
        "--listen".into(),
        format!("unix://{}", home.socket_path.display()).into(),
    ]);
    assert_eq!(spec.arguments, expected);
    assert!(
        spec.environment
            .iter()
            .any(|(name, value)| name == "CODEX_HOME" && value == home.root_dir.as_os_str())
    );
    assert!(spec.environment.iter().any(|(name, value)| name
        == "CODEX_INTERNAL_APP_SERVER_REMOTE_CONTROL_DISABLED"
        && value == "1"));
    let remote = build_launch_spec(Path::new("codex"), &home, epoch, LaunchMode::Create, true);
    for (name, value) in std::env::vars_os() {
        if [
            "CODEX_APP_SERVER_USE_LOCAL_DAEMON",
            "OPENAI_BASE_URL",
            "OPENAI_API_KEY",
            "CODEX_API_KEY",
            "CODEX_ACCESS_TOKEN",
            "CODEX_AUTHAPI_BASE_URL",
            "CODEX_SQLITE_HOME",
            "CODEX_ROUTER_TOKEN",
            "CODEX_HOME",
        ]
        .iter()
        .any(|conflict| name == *conflict)
        {
            continue;
        }
        assert!(remote.environment.contains(&(name, value)));
    }
    expected.insert(expected.len() - 2, "--remote-control".into());
    assert_eq!(remote.arguments, expected);
    assert_eq!(
        adapter.probe_auth(&account).await.unwrap(),
        AuthProbeResult::SignedOut,
        "without a login nobody has to answer"
    );
    signed_in(&home.root_dir);
    let listener = UnixListener::bind(&home.socket_path).unwrap();
    let server = async {
        for (method, params, result) in [
            (
                "account/read",
                json!({"refreshToken":false}),
                json!({"requiresOpenaiAuth":true,"account":{"type":"chatgpt","email":null,"planType":"plus"},"workspaceRouting":{"chatgptAccountId":"workspace","backendOrigin":"https://example.invalid","accountRoutingOverride":"NO_CONSTRAINT"}}),
            ),
            (
                "account/rateLimits/read",
                Value::Null,
                json!({"ordinaryUsageAllowed":false,"rateLimits":{"credits":{"hasCredits":true,"unlimited":true},"spendControlReached":true,"rateLimitReachedType":"workspace_owner_credits_depleted"},"rateLimitsByLimitId":{"model":{"primary":{"usedPercent":100}}}}),
            ),
            (
                "account/login/start",
                json!({"type":"chatgptDeviceCode"}),
                json!({"type":"chatgptDeviceCode","userCode":"test-code","verificationUrl":"https://example.invalid/verify","loginId":"fixture"}),
            ),
            ("account/logout", Value::Null, json!({})),
        ] {
            let mut socket = initialized(&listener).await;
            let request = read(&mut socket).await;
            assert_eq!(request["method"], method);
            assert_eq!(request.get("params"), Some(&params));
            send(&mut socket, json!({"id":request["id"],"result":result})).await;
        }
    };
    let client = async {
        assert!(
            matches!(adapter.probe_auth(&account).await.unwrap(),AuthProbeResult::Authenticated{principal_slot_id,plan_type:Some(plan),..} if Some(principal_slot_id)==account.principal_slot_id && plan=="plus")
        );
        let quota = adapter.probe_quota(&account).await.unwrap();
        assert_eq!(quota.observed_at_ms, clock.utc_now().timestamp_millis());
        assert_eq!(quota.ordinary_usage_allowed, Some(false));
        assert_eq!(quota.credits_unlimited, Some(true));
        assert_eq!(quota.spend_control_reached, Some(true));
        assert_eq!(
            quota.rate_limit_reached_type,
            Some(switchboard_account_contracts::RateLimitReachedType::SpendLimit)
        );
        assert!(quota.windows.is_empty() && quota.buckets["model"].exhausted());
        let ceremony = CeremonyId::new_v7(1, [2; 10]);
        let challenge = adapter
            .begin_device_login(&account, ceremony)
            .await
            .unwrap();
        let OnboardingChallenge::DeviceCode {
            verification_uri,
            user_code,
            expires_at_ms,
        } = challenge
        else {
            panic!("wrong challenge")
        };
        assert_eq!(verification_uri, "https://example.invalid/verify");
        assert_eq!(&*user_code, "test-code");
        assert_eq!(expires_at_ms, clock.utc_now().timestamp_millis() + 600_000);
        adapter.logout(&account).await.unwrap();
        assert!(!root.join("default").exists());
    };
    tokio::join!(server, client);
}

#[tokio::test]
async fn native_notifications_and_stalled_request_respect_the_injected_deadline() {
    let (_guard, root) = fixture_root();
    let homes = CodexHomeManager::new(root.clone(), root.join("default"));
    let home = homes.prepare_profile_home(&profile(1)).unwrap();
    let clock = manual_clock();
    let connector = UnixSocketCodexConnector::new(clock.clone(), Duration::from_secs(5));
    let listener = UnixListener::bind(&home.socket_path).unwrap();
    let (done, wait) = tokio::sync::oneshot::channel();
    let server = async {
        let mut socket = initialized(&listener).await;
        let request = read(&mut socket).await;
        assert_eq!(request["method"], "account/read");
        send(&mut socket,json!({"method":"account/rateLimits/updated","params":{"rateLimits":{"spendControlReached":true}}})).await;
        send(
            &mut socket,
            json!({"method":"account/updated","params":{"authMode":null}}),
        )
        .await;
        send(&mut socket, json!({"id":request["id"],"result":{}})).await;
        let request = read(&mut socket).await;
        assert_eq!(request["method"], "account/rateLimits/read");
        clock.advance(Duration::from_secs(5)).unwrap();
        wait.await.unwrap();
    };
    let client = async {
        let mut rpc = connector.connect(&home).await.unwrap();
        assert!(matches!(
            rpc.request("account/login/start", json!({"type":"chatgptAuthTokens"}))
                .await,
            Err(Error::ForbiddenAuthTokenInjection)
        ));
        assert!(matches!(
            rpc.request(
                "account/login/start",
                json!({"type":"apiKey","apiKey":"fixture-key"})
            )
            .await,
            Err(Error::UnsupportedAuthMethod)
        ));
        rpc.request("account/read", json!({})).await.unwrap();
        let mut owner = AppServerLifecycleOwner::new(clock.clone(), Duration::from_secs(1));
        let event = rpc.next_notification().await.unwrap().unwrap();
        let codex_account_adapter::wire::CodexWireNotification::RateLimits(update) = event else {
            panic!("missing usage event")
        };
        assert_eq!(
            update.rate_limits.spend_control_reached.flatten(),
            Some(true)
        );
        owner.observe_login_notification(
            home.profile_id,
            &rpc.next_notification().await.unwrap().unwrap(),
        );
        assert!(owner.is_signed_out(home.profile_id));
        assert!(matches!(
            rpc.request("account/rateLimits/read", Value::Null).await,
            Err(Error::RequestTimedOut)
        ));
        done.send(()).unwrap();
    };
    tokio::join!(server, client);
}

#[tokio::test]
async fn native_framing_refuses_corrupt_json_and_unrelated_responses() {
    let (_guard, root) = fixture_root();
    let homes = CodexHomeManager::new(root.clone(), root.join("default"));
    let home = homes.prepare_profile_home(&profile(1)).unwrap();
    let listener = UnixListener::bind(&home.socket_path).unwrap();
    let connector = UnixSocketCodexConnector::new(manual_clock(), Duration::from_secs(5));
    for bad in ["{", "42", r#"{"id":"wrong","result":{}}"#] {
        let server = async {
            let mut socket = initialized(&listener).await;
            let _request = read(&mut socket).await;
            socket.send(Message::text(bad)).await.unwrap();
        };
        let client = async {
            let mut rpc = connector.connect(&home).await.unwrap();
            assert!(rpc.request("account/read", json!({})).await.is_err());
        };
        tokio::join!(server, client);
    }
}

#[test]
fn a_start_rejects_a_managed_sibling_even_with_the_own_socket() {
    start_with_wrong_home(false);
}

#[test]
fn a_start_rejects_the_same_profile_in_a_foreign_root() {
    start_with_wrong_home(true);
}

fn start_with_wrong_home(foreign: bool) {
    let (_guard, root) = fixture_root();
    let homes = CodexHomeManager::new(root.clone(), root.join("default"));
    let home = homes.prepare_profile_home(&profile(1)).unwrap();
    let id = home.profile_id;
    let mut owner = AppServerLifecycleOwner::new(manual_clock(), Duration::from_secs(1));
    let epoch = owner.start_door(&home).unwrap();
    let candidate = if foreign {
        CodexHomeManager::new(root.join("foreign"), root.join("default"))
            .prepare_profile_home(&profile(1))
            .unwrap()
    } else {
        let sibling = profile(2);
        let mut spec = homes.prepare_profile_home(&sibling).unwrap();
        spec.socket_path = home.socket_path.clone();
        spec
    };
    let launch =
        |home| build_launch_spec(Path::new("codex"), home, epoch, LaunchMode::Create, false);
    assert!(
        matches!(
            owner.confirm_startup(id, &launch(&candidate)),
            Err(Error::InvalidProfileDirectory { .. })
        ),
        "foreign launch accepted"
    );
    owner.confirm_startup(id, &launch(&home)).unwrap();
}

#[tokio::test]
async fn api_key_login_requires_native_ack_and_matching_private_auth_file() {
    use std::os::unix::fs::PermissionsExt;
    use zeroize::Zeroizing;
    let (_guard, root) = fixture_root();
    let homes = CodexHomeManager::new(root.clone(), root.join("default"));
    let mut account = profile(1);
    account.auth_method = HarnessAuthMethod::ApiKey;
    let home = homes.prepare_profile_home(&account).unwrap();
    let clock = manual_clock();
    let adapter = CodexAccountAdapter::new(
        homes,
        UnixSocketCodexConnector::new(clock.clone(), Duration::from_secs(3)),
        clock,
        "codex".into(),
        false,
        Duration::from_secs(600),
    );
    assert!(
        adapter
            .onboarding_methods()
            .await
            .unwrap()
            .contains(&OnboardingMethod::NativeApiKey)
    );
    assert_eq!(
        adapter.probe_quota(&account).await,
        Err(AdapterPortError::NotSupported)
    );
    let key = || Zeroizing::new("fixture-key".to_owned());
    assert!(
        adapter
            .login_with_api_key(&profile(2), key())
            .await
            .is_err()
    );
    let path = home.root_dir.join("auth.json");
    std::os::unix::fs::symlink("missing", &path).unwrap();
    assert!(matches!(
        adapter.login_with_api_key(&account, key()).await,
        Err(Error::InvalidProfileDirectory { .. })
    ));
    fs::remove_file(&path).unwrap();
    let listener = UnixListener::bind(&home.socket_path).unwrap();
    for (reply, stored, mode, success) in [
        ("chatgptAuthTokens", None, 0o600, false),
        ("apiKey", None, 0o600, false),
        ("apiKey", Some("another-key"), 0o600, false),
        ("apiKey", Some("fixture-key"), 0o644, false),
        ("apiKey", Some("fixture-key"), 0o600, true),
    ] {
        let server = async {
            let mut socket = initialized(&listener).await;
            let request = read(&mut socket).await;
            assert_eq!(request["method"], "account/login/start");
            assert_eq!(
                request["params"],
                json!({"type":"apiKey","apiKey":"fixture-key"})
            );
            if let Some(stored) = stored {
                fs::write(
                    &path,
                    json!({"auth_mode":"apikey", "OPENAI_API_KEY":stored}).to_string(),
                )
                .unwrap();
                fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
            }
            send(
                &mut socket,
                json!({"id":request["id"],"result":{"type":reply}}),
            )
            .await;
        };
        let ((), outcome) = tokio::join!(server, adapter.login_with_api_key(&account, key()));
        assert_eq!(outcome.is_ok(), success);
        if !success && stored.is_some() {
            fs::remove_file(&path).unwrap();
        }
    }
    let server = async {
        let mut socket = initialized(&listener).await;
        let request = read(&mut socket).await;
        assert_eq!(request["method"], "account/read");
        send(&mut socket, json!({"id":request["id"],"result":{"requiresOpenaiAuth":true,"account":{"type":"apiKey"}}})).await;
    };
    let ((), probe) = tokio::join!(server, adapter.probe_auth(&account));
    assert!(
        matches!(probe.unwrap(),AuthProbeResult::Authenticated { auth_mode, plan_type:None, .. } if auth_mode == "apiKey")
    );
    assert!(!root.join("default").exists());
}

#[tokio::test]
async fn check_create_load_and_sync_resume_before_one_minute() {
    use router_clock::RuntimeClock as _;
    use std::time::Duration;
    use switchboard_account_contracts::AccountDirectoryLockPort;
    let clock = manual_clock();
    let (_root, root) = fixture_root();
    let account = profile(1);
    let homes = CodexHomeManager::new(root.clone(), root.join("default"));
    let home = homes.prepare_profile_home(&account).unwrap();
    signed_in(&home.root_dir);
    let adapter = CodexAccountAdapter::new(
        homes.clone(),
        UnixSocketCodexConnector::new(clock.clone(), Duration::from_secs(3)),
        clock.clone(),
        "codex".into(),
        false,
        Duration::from_secs(60),
    );
    let listener = UnixListener::bind(&home.socket_path).unwrap();
    let server = async {
        let mut socket = initialized(&listener).await;
        let request = read(&mut socket).await;
        assert_eq!(request.get("method"), Some(&json!("account/read")));
        send(&mut socket,json!({"id":request.get("id").unwrap(),"result":{"requiresOpenaiAuth":true,"account":null}})).await;
    };
    let epoch = DoorEpoch::initial().next().unwrap();
    let create = || {
        adapter.launch_spec(
            &account,
            &account.owner_person_id,
            epoch,
            LaunchMode::Create,
        )
    };
    let held = homes.lock_directory(&account).await.unwrap();
    let session = workspace_ids::SessionRef {
        machine_id: String::from(account.profile_id).parse().unwrap(),
        session_id: "blocked".parse().unwrap(),
    };
    let mut timed = std::pin::pin!(async {
        tokio::join!(
            create(),
            adapter.launch_spec(
                &account,
                &account.owner_person_id,
                epoch,
                LaunchMode::RestorePinned { session }
            ),
            switchboard_account_profile_lock::ProfileLocks::observe_contention(
                std::sync::Arc::new(tokio::sync::Notify::new()),
                switchboard_account_contracts::WaitEnd::OneMinute,
                adapter.probe_auth(&account)
            ),
            homes.sync_profile_with_retry(
                &account,
                switchboard_account_contracts::WaitEnd::OneMinute,
                clock.as_ref()
            )
        )
    });
    let deadline = clock.monotonic_now() + Duration::from_secs(60);
    tokio::select! {
        _ = &mut timed => panic!("ended before one minute"),
        () = async {
            while clock.active_waits().iter().filter(|w| w.deadline == deadline).count() < 4 {
                tokio::task::yield_now().await;
            }
        } => {}
    }
    clock.advance(Duration::from_secs(61)).unwrap();
    let (started, restored, prompt, synced) = timed.await;
    let expected = format!(
        "Account {:?} has been in use by another update on this Mac for over a minute. Nothing was started or sent. Try again, choose another account, or close the program that is updating it.",
        account.label.as_str()
    );
    assert_eq!(started.err().unwrap().to_string(), expected);
    assert_eq!(restored.err().unwrap().to_string(), expected);
    assert_eq!(prompt.err().unwrap().to_string(), expected);
    assert_eq!(synced.err().unwrap().to_string(), expected);
    let retry = clock.monotonic_now() + Duration::from_millis(100);
    let mut sync = std::pin::pin!(homes.sync_profile_with_retry(
        &account,
        switchboard_account_contracts::WaitEnd::OneMinute,
        clock.as_ref()
    ));
    tokio::select! {
        _ = &mut sync => panic!("sync bypassed the file lock"),
        () = clock.not_due_check_now(retry) => {}
    }
    let mut check = std::pin::pin!(adapter.probe_auth(&account));
    let mut launch = std::pin::pin!(create());
    let session = workspace_ids::SessionRef {
        machine_id: String::from(account.profile_id).parse().unwrap(),
        session_id: "restore".parse().unwrap(),
    };
    let mut load = std::pin::pin!(adapter.launch_spec(
        &account,
        &account.owner_person_id,
        epoch,
        LaunchMode::RestorePinned { session }
    ));
    let deadline = clock.monotonic_now() + Duration::from_secs(10);
    tokio::select! {
        biased;
        _ = &mut load => panic!("load bypassed sync"),
        _ = &mut check => panic!("probe bypassed sync"),
        _ = &mut launch => panic!("launch bypassed sync"),
        () = std::future::ready(()) => {}
    }
    assert_eq!(
        clock
            .active_waits()
            .iter()
            .filter(|w| w.deadline == deadline)
            .count(),
        4
    );
    clock.advance(Duration::from_secs(59)).unwrap();
    let next_retry = clock.monotonic_now() + Duration::from_millis(200);
    tokio::select! {
        biased;
        _ = &mut load => panic!("load ended while waiting"),
        _ = &mut check => panic!("check ended while waiting"),
        _ = &mut launch => panic!("create ended while waiting"),
        _ = &mut sync => panic!("sync ended while waiting"),
        () = clock.not_due_check_now(next_retry) => {}
    }
    drop(held);
    clock.advance(Duration::from_millis(200)).unwrap();
    sync.await.unwrap();
    let ((), checked, launched, loaded) = tokio::join!(server, check, launch, load);
    checked.unwrap();
    launched.unwrap();

    loaded.unwrap();
}

/// The CLI runs beside the Host. A server that already runs would keep its old login.
#[tokio::test]
async fn both_logins_refuse_while_the_accounts_server_runs() {
    use codex_account_adapter::CodexDeviceLogin;
    let (_guard, root) = fixture_root();
    let homes = CodexHomeManager::new(root.clone(), root.join("default"));
    let clock = manual_clock();
    let oauth = profile(1);
    let api_key = AccountProfile {
        auth_method: HarnessAuthMethod::ApiKey,
        ..profile(2)
    };
    let device = || {
        CodexDeviceLogin::start(
            homes.clone(),
            oauth.clone(),
            "/usr/bin/false".into(),
            clock.clone(),
            CeremonyId::new_v7(1, [2; 10]),
            Duration::from_secs(600),
            std::future::pending(),
        )
    };
    let key = || {
        homes.login_with_api_key(
            &api_key,
            Path::new("/usr/bin/false"),
            "fixture-key",
            clock.as_ref(),
        )
    };
    let server = |account| {
        let home = homes.prepare_profile_home(account).unwrap();
        UnixListener::bind(home.socket_path).unwrap()
    };
    let servers = (server(&oauth), server(&api_key));
    assert!(matches!(device().await.err(), Some(Error::ServerRuns)));
    assert!(matches!(key().await, Err(Error::ServerRuns)));
    // Their sockets stay behind, and nobody answers there any more.
    drop(servers);
    assert!(matches!(
        device().await.err(),
        Some(Error::TransportUnavailable)
    ));
    assert!(!matches!(key().await, Ok(()) | Err(Error::ServerRuns)));
}

/// A login program that says its process id once it runs, and then waits for the test. Both
/// go through pipes, so nothing here waits for a time.
struct HeldLogin {
    executable: std::path::PathBuf,
    says: std::path::PathBuf,
    goes_on: std::path::PathBuf,
}

impl HeldLogin {
    fn install(root: &Path, then: &str) -> Self {
        use std::os::unix::fs::PermissionsExt as _;
        let [executable, says, goes_on] =
            ["held-codex", "says", "goes-on"].map(|name| root.join(name));
        for pipe in [&says, &goes_on] {
            let made = std::process::Command::new("/usr/bin/mkfifo")
                .arg(pipe)
                .status()
                .unwrap();
            assert!(made.success());
        }
        let script = format!(
            "#!/bin/sh\nif [ \"$1\" = login ]; then key=$(/bin/cat); fi\necho $$ > '{}'\nread line < '{}'\n{then}\n",
            says.display(),
            goes_on.display(),
        );
        fs::write(&executable, script).unwrap();
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
        Self {
            executable,
            says,
            goes_on,
        }
    }

    async fn runs(&self) -> String {
        let says = self.says.clone();
        let said = tokio::task::spawn_blocking(move || fs::read_to_string(says));
        said.await.unwrap().unwrap().trim().to_owned()
    }

    async fn go_on(&self) {
        let goes_on = self.goes_on.clone();
        let told = tokio::task::spawn_blocking(move || fs::write(goes_on, "go\n"));
        told.await.unwrap().unwrap();
    }
}

fn runs(pid: &str) -> bool {
    std::process::Command::new("/bin/kill")
        .args(["-0", pid])
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap()
        .success()
}

/// The Host looks at the socket under the same lock. It must not start the account's server
/// beside a login that is writing its key.
#[tokio::test]
async fn an_api_key_login_holds_the_account_until_its_program_ended() {
    use switchboard_account_contracts::AccountDirectoryLockPort as _;
    let (_guard, root) = fixture_root();
    let homes = CodexHomeManager::new(root.clone(), root.join("default"));
    let clock = manual_clock();
    let account = AccountProfile {
        auth_method: HarnessAuthMethod::ApiKey,
        ..profile(1)
    };
    let written = r#"umask 077; printf '{"OPENAI_API_KEY":"%s"}' "$key" > "$CODEX_HOME/auth.json""#;
    let program = HeldLogin::install(&root, written);
    let login =
        homes.login_with_api_key(&account, &program.executable, "fixture-key", clock.as_ref());
    let meanwhile = async {
        program.runs().await;
        assert!(homes.lock_directory(&account).await.is_err());
        program.go_on().await;
    };
    let (login, ()) = tokio::join!(login, meanwhile);
    login.unwrap();
    drop(homes.lock_directory(&account).await.unwrap());
}

/// Its server does not listen yet. The account is free again only without it.
#[tokio::test]
async fn a_device_login_holds_the_account_until_it_listens_and_when_given_up_until_it_is_gone() {
    use codex_account_adapter::CodexDeviceLogin;
    use switchboard_account_contracts::AccountDirectoryLockPort as _;
    let (_guard, root) = fixture_root();
    let homes = CodexHomeManager::new(root.clone(), root.join("default"));
    let clock = manual_clock();
    let account = profile(1);
    let program = HeldLogin::install(&root, "exit 1");
    let given_up = tokio::sync::Notify::new();
    let login = CodexDeviceLogin::start(
        homes.clone(),
        account.clone(),
        program.executable.clone(),
        clock.clone(),
        CeremonyId::new_v7(1, [2; 10]),
        Duration::from_secs(600),
        given_up.notified(),
    );
    let give_up = async {
        let pid = program.runs().await;
        assert!(homes.lock_directory(&account).await.is_err());
        given_up.notify_one();
        pid
    };
    let (login, pid) = tokio::join!(login, give_up);
    assert!(matches!(login.err(), Some(Error::TransportUnavailable)));
    assert!(!runs(&pid));
    drop(homes.lock_directory(&account).await.unwrap());
}
