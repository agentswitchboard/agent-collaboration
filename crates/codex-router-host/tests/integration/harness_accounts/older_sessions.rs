//! Carry a pre-account Claude conversation through accounts off, on and off again.
use super::{claude_session_life::load, claude_startup::*, *};
use collaboration_protocol::SessionRef as Target;
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use std::{fs, path::Path};

pub(super) fn recording_agent(root: &Path) -> PathBuf {
    let program = root.join("claude-agent-acp.ts");
    let node = node_test_fixture::node_executable().unwrap();
    let script = include_str!("older-session-agent.ts");
    fs::write(&program, format!("#!{}\n{script}", node.display())).unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
    program
}

fn database(home: &HostHome) -> PathBuf {
    home.service.path().join("provider-operations.sqlite")
}

pub(super) async fn read_pin(home: &HostHome, target: &Target) -> Option<String> {
    let mut db = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(database(home))
            .read_only(true),
    )
    .await
    .unwrap();
    sqlx::query_scalar(
        "SELECT account_profile_id FROM provider_session_records WHERE target_session_id=?",
    )
    .bind(String::from(target.session_id.clone()))
    .fetch_one(&mut db)
    .await
    .unwrap()
}

pub(super) fn launches(root: &Path) -> Vec<serde_json::Value> {
    fs::read_to_string(root.join("launches"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

pub(super) async fn older_turn(boot: &Boot, target: &Target, expected: usize) {
    prompt_claude(boot, target).await;
    let path = boot.root.join(".claude/history");
    wait_for_account_state(
        "the older worker to continue the saved history",
        async || {
            fs::read_to_string(&path)
                .unwrap_or_default()
                .lines()
                .count()
                >= expected
        },
    )
    .await;
    let history = fs::read_to_string(path).unwrap();
    assert_eq!(history.lines().count(), expected);
    let session = String::from(target.session_id.clone());
    assert!(history.lines().all(|id| id == session));
    assert_eq!(read_pin(&boot.home, target).await, None);
}

pub(super) async fn before_accounts() -> (HostHome, Target) {
    let home = HostHome::new();
    let mut db = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(database(&home))
            .create_if_missing(true),
    )
    .await
    .unwrap();
    let shipped = sqlx::migrate::Migrator::with_migrations(
        sqlx::migrate!("../switchboard-session-store/migrations")
            .iter()
            .filter(|m| m.version <= 202612230001)
            .cloned()
            .collect(),
    );
    shipped.run_direct(None, &mut db, false).await.unwrap();
    db.close().await.unwrap();
    let off = boot_in(home, false, &[], Some(owner()), Agent::History).await;
    let target = create_target(&off, human()).await;
    older_turn(&off, &target, 1).await;
    let home = off.stop().await;
    assert_eq!(read_pin(&home, &target).await, None);
    (home, target)
}

#[tokio::test]
async fn older_claude_sessions_keep_their_home_and_history_beside_a_new_account() {
    let (home, target) = before_accounts().await;
    let profile = claude_profile(3, owner());
    let on = boot_in(
        home,
        true,
        std::slice::from_ref(&profile),
        Some(owner()),
        Agent::History,
    )
    .await;
    assert_eq!(launches(&on.root).len(), 2);
    let mut unknown = target.clone();
    unknown.session_id = "not-saved".to_owned().try_into().unwrap();
    assert!(load(&on, &unknown).await.is_err());
    assert_eq!(launches(&on.root).len(), 2);
    let (managed, _) = create_claude_session(&on).await;
    assert_eq!(
        read_pin(&on.home, &managed).await,
        Some(String::from(profile.profile_id))
    );
    assert_eq!(launches(&on.root).len(), 3);
    load(&on, &target).await.unwrap();
    older_turn(&on, &target, 2).await;
    prompt_and_wait(&on, &managed, &profile).await;
    let seen = launches(&on.root);
    assert_eq!(seen.len(), 4);
    assert_eq!(seen[0], seen[3]);
    assert_eq!(seen[0]["proxy"], true);
    // The program that told its capabilities, and the account's worker.
    for managed in &seen[1..3] {
        assert_eq!(managed["managed"], true);
        assert_eq!(managed["proxyAbsent"], true);
    }
    assert_ne!(seen[1]["home"], seen[2]["home"]);
    let home = on.stop().await;
    assert_eq!(read_pin(&home, &target).await, None);
    assert_eq!(
        read_pin(&home, &managed).await,
        Some(String::from(profile.profile_id))
    );
    let off = boot_in(home, false, &[], Some(owner()), Agent::History).await;
    load(&off, &target).await.unwrap();
    older_turn(&off, &target, 3).await;
    let home = off.stop().await;
    assert_eq!(read_pin(&home, &target).await, None);
}

#[tokio::test]
async fn older_claude_missing_token_does_not_disable_managed_creates() {
    let (home, target) = before_accounts().await;
    fs::write(home.root.join("missing-token"), []).unwrap();
    let on = boot_in(
        home,
        true,
        &[claude_profile(3, owner())],
        Some(owner()),
        Agent::History,
    )
    .await;
    let message = load(&on, &target).await.unwrap_err();
    assert!(message.contains("local Router token") && message.contains("restart Host"));
    assert!(!message.contains("exhausted"));
    let (managed, _) = create_claude_session(&on).await;
    assert!(read_pin(&on.home, &managed).await.is_some());
    assert_eq!(read_pin(&on.home, &target).await, None);
    assert_eq!(launches(&on.root).len(), 3);
    on.stop().await;
}

#[tokio::test]
async fn older_claude_invalid_pin_never_falls_back_to_either_home() {
    let (home, target) = before_accounts().await;
    let mut db =
        SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(database(&home)))
            .await
            .unwrap();
    sqlx::query("UPDATE provider_session_records SET account_profile_id='invalid' WHERE target_session_id=?").bind(String::from(target.session_id.clone())).execute(&mut db).await.unwrap();
    db.close().await.unwrap();
    let on = boot_in(
        home,
        true,
        &[claude_profile(3, owner())],
        Some(owner()),
        Agent::History,
    )
    .await;
    assert!(load(&on, &target).await.is_err());
    assert_eq!(launches(&on.root).len(), 2);
    assert_eq!(
        read_pin(&on.home, &target).await.as_deref(),
        Some("invalid")
    );
    on.stop().await;
}

#[tokio::test]
async fn older_claude_five_rejected_starts_stop_until_the_next_open() {
    use router_clock::RuntimeClock;
    let (home, target) = before_accounts().await;
    let marker = home.root.join("refuse-start");
    fs::write(&marker, []).unwrap();
    let on = boot_in(
        home,
        true,
        &[claude_profile(3, owner())],
        Some(owner()),
        Agent::History,
    )
    .await;
    let mut opening = Box::pin(load(&on, &target));
    for (attempt, delay) in [(1, 1), (2, 2), (3, 4), (4, 8)] {
        let pause = Duration::from_secs(delay);
        let retry = on.clock.monotonic_now() + pause;
        tokio::select! {
            result=&mut opening => panic!("open ended at attempt {attempt}: {result:?}"),
            ()=on.clock.not_due_check_now(retry)=>{}
        }
        assert_eq!(launches(&on.root).len(), 2 + attempt);
        on.clock.advance(pause).unwrap();
    }
    let reason = opening.await.unwrap_err();
    // The failed step and its code are the reason. The program's own text can hold secrets.
    for part in [
        "provider ACP initialization failed",
        "code=-32603",
        "open the session again",
    ] {
        assert!(
            reason.contains(part),
            "refusal without {part:?}: {}",
            reason.replace("proxy-canary", "[redacted]")
        );
    }
    assert!(!reason.contains("Claude fixture configuration is invalid"));
    assert!(!reason.contains("exhausted"));
    assert_eq!(launches(&on.root).len(), 7);
    fs::remove_file(marker).unwrap();
    on.clock.advance(Duration::from_secs(3600)).unwrap();
    tokio::task::yield_now().await;
    assert_eq!(launches(&on.root).len(), 7);
    load(&on, &target).await.unwrap();
    assert_eq!(launches(&on.root).len(), 8);
    older_turn(&on, &target, 2).await;
    on.stop().await;
}

#[tokio::test]
async fn older_claude_start_in_progress_keeps_shutdown_waiting() {
    let (home, target) = before_accounts().await;
    fs::write(home.root.join("hold-start"), []).unwrap();
    let on = boot_in(
        home,
        true,
        &[claude_profile(3, owner())],
        Some(owner()),
        Agent::History,
    )
    .await;
    let mut opening = Box::pin(super::claude_session_life::load_from(
        &on.client, &on.root, &target,
    ));
    tokio::select! {
        result=&mut opening=>panic!("open ended before the program initialized: {result:?}"),
        ()=wait_for_account_state("the older program to begin initialization",async || on.root.join("starting").exists())=>{}
    }
    let mut stopping = Box::pin(on.runtime.shutdown());
    tokio::select! {
        biased;
        result=&mut stopping=>panic!("shutdown returned before the in-flight start: {result:?}"),
        ()=tokio::task::yield_now()=>{}
    }
    fs::write(on.root.join("release"), []).unwrap();
    eprintln!("released older program during shutdown");
    tokio::select! {
        result=&mut stopping => result.unwrap(),
        _ = &mut opening => stopping.await.unwrap(),
    }
    assert_eq!(read_pin(&on.home, &target).await, None);
}
