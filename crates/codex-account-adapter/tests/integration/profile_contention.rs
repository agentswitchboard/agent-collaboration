//! Hold the real profile file locks in another process, as a concurrent CLI would.
use super::{Clock, Harness, profile};
use antigravity_account_adapter::{
    AntigravityAccountAdapter, AntigravityCliFuture, AntigravityCliPort, AntigravityHomeManager,
};
use claude_account_adapter::{ClaudeAccountAdapter, ClaudeHomeManager, NativeClaudeCli};
use codex_account_adapter::{CodexAccountAdapter, CodexHomeManager, UnixSocketCodexConnector};
use router_clock::RuntimeClock;
use std::{
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Arc,
    time::Duration,
};
use switchboard_account_contracts::{
    AccountDirectoryLockPort, DoorEpoch, HarnessAccountAdapter, LaunchMode, ProfileQuotaHealth,
};
use switchboard_credential_custody::{HarnessToken, SealedFileCustodyBackend};

struct QuotaCli;
impl AntigravityCliPort for QuotaCli {
    fn probe_auth_status<'a>(
        &'a self,
        _: &'a Path,
        _: Option<&'a HarnessToken>,
    ) -> AntigravityCliFuture<'a, Option<String>> {
        Box::pin(std::future::ready(Ok(None)))
    }
    fn probe_quota<'a>(
        &'a self,
        _: &'a Path,
        _: Option<&'a HarnessToken>,
        observed_at_ms: i64,
    ) -> AntigravityCliFuture<'a, ProfileQuotaHealth> {
        Box::pin(std::future::ready(Ok(ProfileQuotaHealth {
            observed_at_ms,
            ..Default::default()
        })))
    }
}

const CHILD_ROOT: &str = "TEST_PROFILE_LOCK_ROOT";

#[tokio::test]
async fn hold_profile_files() {
    let Some(root) = std::env::var_os(CHILD_ROOT).map(PathBuf::from) else {
        return;
    };
    let mut account = profile(1);
    let codex = CodexHomeManager::for_router_root(&root, root.join(".codex")).unwrap();
    let _codex_guard = codex.lock_directory(&account).await.unwrap();
    account.harness = Harness::Claude;
    let claude = ClaudeHomeManager::for_router_root(&root, root.join(".claude")).unwrap();
    let _claude_guard = claude.lock_directory(&account).await.unwrap();
    account.harness = Harness::Antigravity;
    let agy = AntigravityHomeManager::for_router_root(&root, root.join(".gemini")).unwrap();
    let _agy_guard = agy.lock_directory(&account).await.unwrap();
    println!("PROFILE-LOCKS-HELD");
    std::io::stdout().flush().unwrap();
    let mut release = [0];
    std::io::stdin().read_exact(&mut release).unwrap();
    assert_eq!(release, [1]);
    println!("PROFILE-LOCKS-RELEASED");
}

async fn create_and_load(adapter: &impl HarnessAccountAdapter) {
    let mut account = profile(1);
    account.harness = adapter.harness_kind();
    let epoch = DoorEpoch::initial().next().unwrap();
    let session = workspace_ids::SessionRef {
        machine_id: String::from(account.profile_id).parse().unwrap(),
        session_id: "restore".parse().unwrap(),
    };
    let launch = |mode| adapter.launch_spec(&account, &account.owner_person_id, epoch, mode);
    let (create, load) = tokio::join!(
        launch(LaunchMode::Create),
        launch(LaunchMode::RestorePinned { session })
    );
    create.unwrap();
    load.unwrap();
}

#[tokio::test]
async fn external_profile_locks_allow_create_load_check_and_sync_at_59_seconds() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let root = dir.path().canonicalize().unwrap();
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let clock = super::super::manual_clock();
    let agy_clock = Arc::new(Clock(clock.clone()));
    let timeout = Duration::from_secs(5);
    let backend = Arc::new(SealedFileCustodyBackend::open(root.join("custody"), 100).unwrap());
    let store = backend.store_id();
    let homes = CodexHomeManager::for_router_root(&root, root.join(".codex")).unwrap();
    let codex = CodexAccountAdapter::new(
        homes.clone(),
        UnixSocketCodexConnector::new(clock.clone(), timeout),
        clock.clone(),
        "/usr/bin/false".into(),
        false,
        timeout,
    );
    let claude_executable = root.join("claude-usage");
    std::fs::write(&claude_executable, r#"#!/bin/sh
set -eu
IFS= read -r init
echo '{"type":"control_response","response":{"request_id":"initialize","subtype":"success","response":{}}}'
IFS= read -r usage
echo '{"type":"control_response","response":{"request_id":"usage","subtype":"success","response":{"rate_limits_available":true,"rate_limits":{"seven_day":{"utilization":5,"resets_at":null}}}}}'
"#).unwrap();
    std::fs::set_permissions(&claude_executable, std::fs::Permissions::from_mode(0o700)).unwrap();
    let claude = ClaudeAccountAdapter::new(
        ClaudeHomeManager::for_router_root(&root, root.join(".claude")).unwrap(),
        NativeClaudeCli::new(claude_executable, clock.clone(), timeout, vec![]),
        backend.clone(),
        store,
        clock.clone(),
    );
    let agy = AntigravityAccountAdapter::new(
        AntigravityHomeManager::for_router_root(&root, root.join(".gemini")).unwrap(),
        QuotaCli,
        backend,
        store,
        agy_clock.clone(),
    );

    let (_, module) = module_path!().split_once("::").unwrap();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            &format!("{module}::hold_profile_files"),
            "--nocapture",
        ])
        .env_clear()
        .env(CHILD_ROOT, &root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    while !line.contains("PROFILE-LOCKS-HELD") {
        line.clear();
        assert_ne!(
            output.read_line(&mut line).unwrap(),
            0,
            "child never acquired locks"
        );
    }
    let codex_profile = profile(1);
    let mut claude_profile = profile(1);
    claude_profile.harness = Harness::Claude;
    let mut agy_profile = profile(1);
    agy_profile.harness = Harness::Antigravity;
    let socket = codex_account_adapter::socket_path_for(&root, codex_profile.profile_id).unwrap();
    super::super::native_door::signed_in(&homes.profile_folder(codex_profile.profile_id));
    let listener = tokio::net::UnixListener::bind(socket).unwrap();
    let mut refusal = std::pin::pin!(async {
        let epoch = DoorEpoch::initial().next().unwrap();
        let session = workspace_ids::SessionRef {
            machine_id: String::from(claude_profile.profile_id).parse().unwrap(),
            session_id: "existing".parse().unwrap(),
        };
        tokio::join!(
            claude.launch_spec(
                &claude_profile,
                &claude_profile.owner_person_id,
                epoch,
                LaunchMode::Create
            ),
            claude.launch_spec(
                &claude_profile,
                &claude_profile.owner_person_id,
                epoch,
                LaunchMode::RestorePinned { session }
            ),
            claude.wait_for_dispatch(&claude_profile),
            claude.homes().sync_profile_with_retry(
                &claude_profile,
                switchboard_account_contracts::WaitEnd::OneMinute,
                clock.as_ref()
            )
        )
    });
    let deadline = clock.monotonic_now() + Duration::from_secs(60);
    tokio::select! {
        _ = &mut refusal => panic!("cross-process wait ended early"),
        () = async {
            while clock.active_waits().iter().filter(|w|w.deadline == deadline).count() < 4 {
                tokio::task::yield_now().await;
            }
        } => {}
    }
    clock.advance(Duration::from_secs(61)).unwrap();
    let (create, load, prompt, sync) = refusal.await;
    for message in [
        create.err().unwrap().to_string(),
        load.err().unwrap().to_string(),
        prompt.err().unwrap().to_string(),
        sync.err().unwrap().to_string(),
    ] {
        assert_eq!(
            message,
            r#"Account "fixture" has been in use by another update on this Mac for over a minute. Nothing was started or sent. Try again, choose another account, or close the program that is updating it."#
        );
    }
    let server = async {
        use super::super::native_door::{initialized, read, send};
        use serde_json::json;
        let mut peer = initialized(&listener).await;
        let request = read(&mut peer).await;
        assert_eq!(request.get("method"), Some(&json!("account/read")));
        send(&mut peer, json!({"id":request.get("id").unwrap(),"result":{"requiresOpenaiAuth":true,"account":null}})).await;
    };
    let mut pending = std::pin::pin!(async {
        let ((), (), (), (), auth, claude_check, agy_check, codex_sync, claude_sync, agy_sync) = tokio::join!(
            create_and_load(&codex),
            async {
                let ((), prompt) = tokio::join!(
                    create_and_load(&claude),
                    claude.wait_for_dispatch(&claude_profile)
                );
                prompt.unwrap();
            },
            create_and_load(&agy),
            server,
            codex.probe_auth(&codex_profile),
            claude.probe_quota(&claude_profile),
            agy.probe_quota(&agy_profile),
            homes.sync_profile_with_retry(
                &codex_profile,
                switchboard_account_contracts::WaitEnd::OneMinute,
                clock.as_ref()
            ),
            claude.homes().sync_profile_with_retry(
                &claude_profile,
                switchboard_account_contracts::WaitEnd::OneMinute,
                clock.as_ref()
            ),
            agy.homes().sync_profile_with_retry(
                &agy_profile,
                switchboard_account_contracts::WaitEnd::OneMinute,
                agy_clock.as_ref()
            )
        );
        auth.unwrap();
        assert_eq!(claude_check.unwrap().windows[0].used_percent(), 5);
        agy_check.unwrap();
        codex_sync.unwrap();
        claude_sync.unwrap();
        agy_sync.unwrap();
    });
    for delay in [100, 200] {
        let retry = clock.monotonic_now() + Duration::from_millis(delay);
        tokio::select! {
            _ = &mut pending => panic!("creates escaped the child process locks"),
            () = async {
                while clock.active_waits().iter().filter(|wait|wait.deadline == retry).count() != 3 {
                    tokio::task::yield_now().await;
                }
            } => {}
        }
        if delay == 100 {
            clock.advance(Duration::from_secs(59)).unwrap();
        }
    }
    child.stdin.take().unwrap().write_all(&[1]).unwrap();
    let mut receipt = String::new();
    output.read_to_string(&mut receipt).unwrap();
    assert!(child.wait().unwrap().success());
    assert!(receipt.contains("PROFILE-LOCKS-RELEASED"));
    assert!(receipt.contains("test result: ok. 1 passed;"));
    clock.advance(Duration::from_millis(200)).unwrap();
    pending.await;
}
