//! Hold the real profile file locks in another process, as a concurrent CLI would.
use super::{Clock, Harness, profile};
use antigravity_account_adapter::{
    AntigravityAccountAdapter, AntigravityHomeManager, NativeAntigravityCli,
};
use claude_account_adapter::{ClaudeAccountAdapter, ClaudeHomeManager, NativeClaudeCli};
use codex_account_adapter::{CodexAccountAdapter, CodexHomeManager, UnixSocketCodexConnector};
use router_clock::{ManualClock, RuntimeClock};
use std::{
    io::{BufRead, BufReader, Read, Write},
    path::PathBuf,
    process::{Command, Stdio},
    sync::Arc,
    time::Duration,
};
use switchboard_account_contracts::{
    AccountDirectoryLockPort, AdapterPortError, DoorEpoch, HarnessAccountAdapter, LaunchMode,
};
use switchboard_credential_custody::SealedFileCustodyBackend;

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

async fn expect_busy(adapter: &impl HarnessAccountAdapter, clock: &ManualClock) {
    let mut account = profile(1);
    account.harness = adapter.harness_kind();
    let epoch = DoorEpoch::initial().next().unwrap();
    let mut create = std::pin::pin!(adapter.launch_spec(
        &account,
        &account.owner_person_id,
        epoch,
        LaunchMode::Create
    ));
    let retry = clock.monotonic_now() + Duration::from_millis(100);
    tokio::select! {
        _ = &mut create => panic!("create bypassed the external profile lock"),
        () = clock.not_due_check_now(retry) => {}
    }
    clock.advance(Duration::from_secs(10)).unwrap();
    assert!(matches!(create.await, Err(AdapterPortError::Busy)));
}

#[tokio::test]
async fn external_profile_locks_refuse_all_three_creates_at_the_deadline() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let root = dir.path().canonicalize().unwrap();
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let clock = super::super::manual_clock();
    let agy_clock = Arc::new(Clock(clock.clone()));
    let timeout = Duration::from_secs(5);
    let backend = Arc::new(SealedFileCustodyBackend::open(root.join("custody"), 100).unwrap());
    let store = backend.store_id();
    let codex = CodexAccountAdapter::new(
        CodexHomeManager::for_router_root(&root, root.join(".codex")).unwrap(),
        UnixSocketCodexConnector::new(clock.clone(), timeout),
        clock.clone(),
        "/usr/bin/false".into(),
        false,
        timeout,
    );
    let claude = ClaudeAccountAdapter::new(
        ClaudeHomeManager::for_router_root(&root, root.join(".claude")).unwrap(),
        NativeClaudeCli::new("/usr/bin/false".into(), clock.clone(), timeout, vec![]),
        backend.clone(),
        store,
        clock.clone(),
    );
    let agy = AntigravityAccountAdapter::new(
        AntigravityHomeManager::for_router_root(&root, root.join(".gemini")).unwrap(),
        NativeAntigravityCli::new("/usr/bin/false".into(), agy_clock.clone(), timeout, vec![]),
        backend,
        store,
        agy_clock,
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
    expect_busy(&codex, &clock).await;
    expect_busy(&claude, &clock).await;
    expect_busy(&agy, &clock).await;
    child.stdin.take().unwrap().write_all(&[1]).unwrap();
    let mut receipt = String::new();
    output.read_to_string(&mut receipt).unwrap();
    assert!(child.wait().unwrap().success());
    assert!(receipt.contains("PROFILE-LOCKS-RELEASED"));
    assert!(receipt.contains("test result: ok. 1 passed;"));
}
