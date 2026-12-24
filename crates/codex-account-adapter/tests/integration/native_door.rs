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
    AdapterPortError, AuthProbeResult, CeremonyId, DoorEpoch, EpochBoundAppServerLiveness,
    HarnessAccountAdapter, LaunchMode, OnboardingChallenge, OnboardingMethod, ProfileHomeKind,
};
use tokio::net::{UnixListener, UnixStream};
use tokio_tungstenite::{WebSocketStream, accept_async, tungstenite::Message};
use workspace_ids::SessionRef;

async fn read(socket: &mut WebSocketStream<UnixStream>) -> Value {
    let message = socket.next().await.unwrap().unwrap();
    serde_json::from_slice(&message.into_data()).unwrap()
}
async fn send(socket: &mut WebSocketStream<UnixStream>, body: Value) {
    socket.send(Message::text(body.to_string())).await.unwrap();
}
async fn initialized(listener: &UnixListener) -> WebSocketStream<UnixStream> {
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
    let homes = CodexHomeManager::new(root.clone(), root.join("default"), vec![]);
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
            owner.attach_pinned_session(pin.clone(), id, old).unwrap();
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
    assert!(
        owner
            .attach_pinned_session(session.clone(), id, next)
            .is_err()
    );
    for (target, epoch) in [(id, old), (id, next), (sibling.profile_id, sibling_epoch)] {
        assert!(
            owner
                .validate_prompt_dispatch(&session, target, epoch)
                .is_err()
        );
    }
    assert!(
        owner
            .restore_pinned_session(&session, sibling.profile_id, sibling_epoch, |_| panic!(
                "sibling selected"
            ))
            .is_err()
    );
    assert!(
        owner
            .restore_pinned_session(&session, id, next, |mode| Ok(build_launch_spec(
                Path::new("codex"),
                &sibling,
                next,
                mode,
                false
            )))
            .is_err()
    );
    assert!(owner.validate_prompt_dispatch(&session, id, next).is_err());
    assert!(
        owner
            .restore_pinned_session(&session, id, next, |mode| {
                let mut launch = build_launch_spec(Path::new("codex"), &sibling, next, mode, false);
                launch.socket_path = home.socket_path.clone();
                Ok(launch)
            })
            .is_err()
    );
    let spec = owner
        .restore_pinned_session(&session, id, next, |mode| {
            Ok(build_launch_spec(
                Path::new("codex"),
                &home,
                next,
                mode,
                false,
            ))
        })
        .unwrap();
    assert_eq!(
        spec.mode,
        LaunchMode::RestorePinned {
            session: session.clone()
        }
    );
    assert_eq!(spec.door_epoch, next);
    assert_eq!(spec.codex_home, home.root_dir);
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
    let homes = CodexHomeManager::new(root.clone(), root.join("default"), vec![]);
    let mut account = profile(1);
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
    assert!(!adapter.policy().supports_extension_projection);
    assert!(matches!(
        adapter.project_extensions(&account, 1, "fixture").await,
        Err(AdapterPortError::NotSupported)
    ));
    let epoch = DoorEpoch::initial().next().unwrap();
    assert!(matches!(
        adapter
            .launch_spec(&account, epoch, LaunchMode::Create)
            .await,
        Err(AdapterPortError::NotSupported)
    ));
    let switchboard_account_contracts::CredentialClass::Personal { owner_person_id } =
        &account.credential
    else {
        panic!("personal fixture")
    };
    let spec = adapter
        .launch_spec_for_requester(&account, owner_person_id, epoch, LaunchMode::Create)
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
        "app-server".into(),
        "--listen".into(),
        format!("unix://{}", home.socket_path.display()).into(),
    ]);
    assert_eq!(spec.arguments, expected);
    assert_eq!(
        spec.environment,
        vec![
            (
                OsString::from("CODEX_HOME"),
                home.root_dir.clone().into_os_string()
            ),
            (
                "CODEX_INTERNAL_APP_SERVER_REMOTE_CONTROL_DISABLED".into(),
                "1".into()
            )
        ]
    );
    let remote = build_launch_spec(Path::new("codex"), &home, epoch, LaunchMode::Create, true);
    assert_eq!(remote.environment.len(), 1);
    expected.insert(expected.len() - 2, "--remote-control".into());
    assert_eq!(remote.arguments, expected);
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
        assert!(matches!(
            adapter
                .begin_onboarding(&account, ceremony, OnboardingMethod::NativeApiKey)
                .await,
            Err(AdapterPortError::NotSupported)
        ));
        let challenge = adapter
            .begin_onboarding(&account, ceremony, OnboardingMethod::DeviceCode)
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
        account.home = ProfileHomeKind::DefaultHome;
        assert!(matches!(
            adapter.begin_device_login(&account, ceremony, false).await,
            Err(Error::DefaultHomeConfirmationRequired)
        ));
        assert!(matches!(
            adapter.logout(&account, false).await,
            Err(Error::DefaultHomeConfirmationRequired)
        ));
        let lock = fs::File::create(root.join("host.lock")).unwrap();
        lock.try_lock().unwrap();
        assert!(matches!(
            adapter.begin_device_login(&account, ceremony, true).await,
            Err(Error::HostLockHeld)
        ));
        assert!(matches!(
            adapter.logout(&account, true).await,
            Err(Error::HostLockHeld)
        ));
        drop(lock);
        adapter.logout(&account, true).await.unwrap();
        assert!(!root.join("default").exists());
    };
    tokio::join!(server, client);
}

#[tokio::test]
async fn native_notifications_and_stalled_request_respect_the_injected_deadline() {
    let (_guard, root) = fixture_root();
    let homes = CodexHomeManager::new(root.clone(), root.join("default"), vec![]);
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
        rpc.request("account/read", json!({})).await.unwrap();
        let mut owner = AppServerLifecycleOwner::new(clock.clone(), Duration::from_secs(1));
        for at in [3, 4] {
            let notification = rpc.next_notification().await.unwrap().unwrap();
            owner
                .apply_notification(home.profile_id, notification, at)
                .unwrap();
        }
        assert_eq!(
            owner
                .quota_health(home.profile_id)
                .unwrap()
                .spend_control_reached,
            Some(true)
        );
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
    let homes = CodexHomeManager::new(root.clone(), root.join("default"), vec![]);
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
fn restore_rejects_default_sibling_even_with_the_pinned_socket() {
    restore_with_wrong_home(ProfileHomeKind::DefaultHome, false);
}

#[test]
fn restore_rejects_managed_sibling_even_with_the_pinned_socket() {
    restore_with_wrong_home(ProfileHomeKind::ManagedIsolated, false);
}

#[test]
fn restore_rejects_the_same_profile_in_a_foreign_root() {
    restore_with_wrong_home(ProfileHomeKind::ManagedIsolated, true);
}

fn restore_with_wrong_home(kind: ProfileHomeKind, foreign: bool) {
    let (_guard, root) = fixture_root();
    let homes = CodexHomeManager::new(root.clone(), root.join("default"), vec![]);
    let home = homes.prepare_profile_home(&profile(1)).unwrap();
    let id = home.profile_id;
    let session = SessionRef {
        machine_id: String::from(id).parse().unwrap(),
        session_id: "pinned".parse().unwrap(),
    };
    let clock = manual_clock();
    let mut owner = AppServerLifecycleOwner::new(clock.clone(), Duration::from_secs(1));
    let old = owner.start_door(&home).unwrap();
    owner.mark_ready(id, old).unwrap();
    owner
        .attach_pinned_session(session.clone(), id, old)
        .unwrap();
    owner.on_door_crashed(id, old).unwrap();
    clock.advance(Duration::from_secs(2)).unwrap();
    let next = owner.start_door(&home).unwrap();
    owner.mark_ready(id, next).unwrap();
    let candidate = if foreign {
        CodexHomeManager::new(root.join("foreign"), root.join("default"), vec![])
            .prepare_profile_home(&profile(1))
            .unwrap()
    } else {
        let mut sibling = profile(2);
        sibling.home = kind;
        let mut spec = homes.prepare_profile_home(&sibling).unwrap();
        spec.socket_path = home.socket_path.clone();
        spec
    };
    let result = owner.restore_pinned_session(&session, id, next, |mode| {
        Ok(build_launch_spec(
            Path::new("codex"),
            &candidate,
            next,
            mode,
            false,
        ))
    });
    assert!(
        matches!(result, Err(Error::PinnedSessionFenced { .. })),
        "foreign launch accepted"
    );
    assert!(owner.validate_prompt_dispatch(&session, id, next).is_err());
    owner
        .restore_pinned_session(&session, id, next, |mode| {
            Ok(build_launch_spec(
                Path::new("codex"),
                &home,
                next,
                mode,
                false,
            ))
        })
        .unwrap();
    owner.validate_prompt_dispatch(&session, id, next).unwrap();
}
