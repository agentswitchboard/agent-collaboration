//! Manual switching through the enrolled Host, command HTTP surface and isolated ACP processes.
use super::super::{
    live_session::{create_for_endpoint, prompt},
    read_client::ticket_credential,
};
use super::*;
use codex_router_host::{ExternalProviderLaunchBinding, ExternalProviderStartup, McpStdioBridge};
use codex_router_state::{
    antigravity_accounts::{
        AntigravityAccountId, AntigravityAccountLabel, AntigravityProfileHome, EnrolledPrincipal,
    },
    provider_proxy_database_path,
    sqlite::AsyncSqliteStateStore,
};
use serde_json::Value;
use std::fs;
use switchboard_session_calls::{CommandAction, CommandRequest, PromptPart, PromptSettings};

fn id(n: u32) -> String {
    format!("019f0000-0000-7000-8000-{n:012x}")
}

async fn start(shared: bool) -> (V10Stack, String, [(String, PathBuf); 2]) {
    let clock = Arc::new(ManualClock::new(EPOCH.parse().expect("epoch")));
    let mut stack = V10Stack::prepare_sessions(
        Exposure::LoopbackOnly,
        StackSessions::DailyCommands,
        clock.clone(),
    )
    .await;
    let root = stack.work_directory();
    let accounts = AsyncSqliteStateStore::open(&provider_proxy_database_path(root))
        .await
        .expect("store");
    let profiles = private_directory(&root.join("antigravity-accounts"));
    let mut rows = Vec::new();
    for (label, prefix, quota) in [("first", "1", "0.9"), ("second", "2", "0.5")] {
        let now = clock.utc_now();
        let account = AntigravityAccountId::new(now).expect("id");
        let key = account.uuid().to_string();
        let home = private_directory(&private_directory(&profiles.join(&key)).join("home"));
        fs::create_dir_all(home.join(".gemini/antigravity-cli/conversations")).expect("data");
        for (name, value) in [
            ("principal", label),
            ("quota", quota),
            ("prefix", prefix),
            ("action", "history"),
        ] {
            fs::write(home.join(name), value).expect("profile");
        }
        accounts
            .register_antigravity_account(
                account,
                &AntigravityAccountLabel::parse(label).expect("label"),
                &AntigravityProfileHome::parse(&home).expect("home"),
                &EnrolledPrincipal::from_status(label).expect("principal"),
                now,
            )
            .await
            .expect("register");
        rows.push((key, home));
    }
    accounts.close().await.expect("close");
    node_test_fixture::write_node_fixture(
        &root.join("agy"),
        acp_provider_adapters::ANTIGRAVITY_FIXTURE,
        &Value::Null,
    )
    .expect("peer");
    let ticket = boot(&mut stack, shared).await;
    (stack, ticket, rows.try_into().expect("two profiles"))
}
async fn boot(stack: &mut V10Stack, shared: bool) -> String {
    let root = stack.work_directory();
    let clock = stack.clock.clone();
    let mut binding =
        ExternalProviderLaunchBinding::antigravity(root.join("agy"), vec!["acp".into()])
            .expect("binding")
            .with_mcp_stdio_bridge(McpStdioBridge {
                executable: PathBuf::from("/fixture/bin/codex-router"),
                arguments: vec!["mcp-stdio-bridge".into()],
            });
    binding.antigravity_root = Some(root.to_owned());
    binding.antigravity_shared_app_data_dir = shared.then(|| root.join("shared"));
    let (tx, rx) = watch::channel(false);
    stack.ticket_ready = rx;
    let fixture = observed_message_system_fixture(
        stack.enrolled.clone(),
        stack.link.clone(),
        clock.clone(),
        tx,
    );
    stack
        .start_configured(
            fixture,
            vec![ExternalProviderStartup::Launch(Box::new(binding))],
            clock,
        )
        .await;
    let ticket = ticket_credential(&stack.owner_ticket().await);
    stack.reader = DirectReader::unix_socket(&stack.collaboration_directory().join("control.sock"));
    assert_eq!(stack.inspect_when_ready(&ticket).await.status, 200);
    ticket
}

#[tokio::test]
async fn manual_switch_used_to_fresh_succeeds_after_shared_boot() {
    let (mut stack, _, [(_, first), (b, second)]) = Box::pin(start(false)).await;
    let target = chat(&stack, 801, "before upgrade").await;
    let session = String::from(target.session_id.clone());
    stack.stop().await;
    let ticket = Box::pin(boot(&mut stack, true)).await;
    let dir = ".gemini/antigravity-cli/conversations";
    let linked = [first.join(dir).is_symlink(), second.join(dir).is_symlink()];
    let outcome = call(
        &stack,
        &ticket,
        "session_account_switch",
        json!({
            "address": stack.address_of(&session), "requestId": id(805), "targetProfileId": b,
            "timing": "atTurnEnd", "readVersion": 3
        }),
    )
    .await;
    assert_eq!(outcome["kind"], "switched", "{outcome} links {linked:?}");
    assert_eq!(linked, [false, false]);
    prompt(&stack, &target, &id(806), "after switch").await;
    assert!(
        fs::read_to_string(second.join("answers"))
            .unwrap()
            .lines()
            .any(|line| line == format!("{session}:before upgrade"))
    );
    stack.stop().await;
}
#[tokio::test]
async fn manual_switch_boot_preserves_profiles_with_split_skills() {
    let (mut stack, _, [(_, first), (_, second)]) = Box::pin(start(false)).await;
    stack.stop().await;
    let config = stack.work_directory().join("config/skills");
    let shared = stack.work_directory().join("shared/skills");
    for dir in [&config, &shared] {
        fs::create_dir_all(dir).unwrap();
    }
    fs::write(config.join("native"), "keep").unwrap();
    fs::write(shared.join("older"), "original").unwrap();
    for home in [&first, &second] {
        fs::remove_file(home.join("starts")).unwrap();
        std::os::unix::fs::symlink(&config, home.join(".gemini/antigravity-cli/skills")).unwrap();
    }
    Box::pin(boot(&mut stack, true)).await;
    for home in [&first, &second] {
        assert!(home.join("starts").is_file());
        let data = home.join(".gemini/antigravity-cli");
        assert_eq!(fs::read_link(data.join("skills")).unwrap(), config);
        assert!(!data.join("conversations").is_symlink());
    }
    chat(&stack, 705, "split skills").await;
    assert_eq!(fs::read(config.join("native")).unwrap(), b"keep");
    assert_eq!(fs::read(shared.join("older")).unwrap(), b"original");
    stack.stop().await;
}
#[tokio::test]
async fn manual_switch_boot_accepts_agy_relocated_skills() {
    use std::os::unix::fs::symlink;
    for used in [true, false] {
        let (mut stack, _, [(_, first), (_, second)]) = Box::pin(start(false)).await;
        if used {
            chat(&stack, 701, "before relocation").await;
        }
        stack.stop().await;
        let config = stack.work_directory().join("config/skills");
        let shared = stack.work_directory().join("shared");
        fs::create_dir_all(&config).unwrap();
        fs::create_dir_all(&shared).unwrap();
        symlink(&config, first.join(".gemini/antigravity-cli/skills")).unwrap();
        if used {
            symlink(&config, second.join(".gemini/antigravity-cli/skills")).unwrap();
        }
        symlink(&config, shared.join("skills")).unwrap();
        for home in [&first, &second] {
            fs::remove_file(home.join("starts")).unwrap();
        }
        Box::pin(boot(&mut stack, true)).await;
        for home in [&first, &second] {
            assert!(home.join("starts").is_file());
            assert_eq!(
                home.join(".gemini/antigravity-cli/skills")
                    .canonicalize()
                    .unwrap(),
                config.canonicalize().unwrap()
            );
        }
        for home in [&first, &second] {
            assert_eq!(
                home.join(".gemini/antigravity-cli/conversations")
                    .is_symlink(),
                !used
            );
        }
        chat(&stack, 703, "after relocation").await;
        stack.stop().await;
    }
}
#[tokio::test]
async fn manual_switch_deferred_linking_still_rejects_foreign_links() {
    let (mut stack, _, [(_, first), (_, second)]) = Box::pin(start(false)).await;
    chat(&stack, 811, "legacy").await;
    stack.stop().await;
    for home in [&first, &second] {
        fs::remove_file(home.join("starts")).unwrap();
    }
    std::os::unix::fs::symlink(
        stack.work_directory(),
        second.join(".gemini/antigravity-cli/plugin_data"),
    )
    .unwrap();
    Box::pin(boot(&mut stack, true)).await;
    assert!(first.join("starts").exists());
    assert!(!second.join("starts").exists());
    stack.stop().await;
}
async fn chat(stack: &V10Stack, n: u32, text: &str) -> SessionRef {
    let target = create_for_endpoint(
        &stack.supervisor(),
        &stack.session,
        stack.work_directory(),
        stack.owner(),
        &id(n),
        None,
        "antigravity-local",
    )
    .await;
    prompt(stack, &target, &id(n + 1), text).await;
    target
}
async fn call(stack: &V10Stack, ticket: &str, tool: &str, args: Value) -> Value {
    let answer = stack
        .reader
        .call(tool, &args, Some(ticket))
        .await
        .expect("HTTP");
    assert_eq!(answer.status, 200, "{tool}");
    answer.structured()
}
#[tokio::test]
async fn manual_switch_round_trip_preserves_context_sibling_and_queued_commands() {
    Box::pin(exercise(MoveCase::RoundTrip)).await;
}
#[tokio::test]
async fn manual_switch_failed_reload_resumes_queue_on_source() {
    Box::pin(exercise(MoveCase::RejectLoad)).await;
}
#[tokio::test]
async fn manual_switch_waiting_for_lock_resumes_queue_on_source() {
    Box::pin(exercise(MoveCase::Locked)).await;
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum MoveCase {
    RoundTrip,
    RejectLoad,
    Locked,
}
async fn exercise(case: MoveCase) {
    Box::pin(exercise_profiles(case, false)).await;
}
#[tokio::test]
async fn manual_switch_shared_profiles() {
    for case in [MoveCase::RoundTrip, MoveCase::RejectLoad, MoveCase::Locked] {
        Box::pin(exercise_profiles(case, true)).await;
    }
}
async fn exercise_profiles(case: MoveCase, shared: bool) {
    let (mut stack, ticket, [(a, first), (b, second)]) = Box::pin(start(shared)).await;
    for home in [&first, &second] {
        assert_eq!(
            home.join(".gemini/antigravity-cli/conversations")
                .is_symlink(),
            shared
        );
    }
    let target = chat(&stack, 501, "turn one").await;
    let sibling = chat(&stack, 503, "sibling").await;
    let session = String::from(target.session_id.clone());
    let address = stack.address_of(&session);
    let supervisor = stack.supervisor();
    let sibling_owner = supervisor
        .session_door(&sibling)
        .expect("door")
        .existing(&sibling)
        .expect("owner");
    let switch = async |n: u32, profile: &str| {
        call(&stack,&ticket,"session_account_switch",json!({"address":address,"requestId":id(n),"targetProfileId":profile,"timing":"atTurnEnd","readVersion":3})).await
    };
    let hold = stack
        .runtime()
        .session_commands()
        .expect("commands")
        .hold_account_backup_for_test()
        .await
        .expect("runtime");
    let locked = case == MoveCase::Locked;
    let _external = locked.then(|| {
        fs::File::open(first.join(format!(
            ".gemini/antigravity-cli/conversations/{session}.db"
        )))
        .expect("external holder")
    });
    if case == MoveCase::RejectLoad {
        fs::write(second.join("reject-load"), []).expect("reject B");
    }
    let load = json!({"address":address,"operationId":id(530)});
    let reached = tokio::sync::Notify::new();
    let external_load = async {
        if case != MoveCase::RoundTrip {
            return;
        }
        reached.notified().await;
        let loading = stack
            .reader
            .call_as_owner("session_read_load", &load, &ticket, &stack.owner_proof())
            .await
            .expect("load")
            .structured();
        assert!(
            matches!(
                loading["body"]["state"].as_str(),
                Some("loading" | "loaded")
            ),
            "{loading}"
        );
    };
    let during = async {
        loop {
            let options = call(
                &stack,
                &ticket,
                "session_account_options",
                json!({"address":address,"readVersion":3}),
            )
            .await;
            if options["switchState"]["phase"]
                == if locked {
                    "quiescingSource"
                } else {
                    "backingUp"
                }
            {
                break;
            }
            assert_eq!(options["currentProfileId"], a, "{options}");
            tokio::task::yield_now().await;
        }
        reached.notify_one();
        for (n, version, why) in [
            (506, ReadContractVersion::V3, "accountSwitching"),
            (507, ReadContractVersion::V2, "stopSettling"),
        ] {
            let command = CommandRequest {
                address: address.clone(),
                request_id: id(n).parse().expect("id"),
                read_version: version,
                display_alias: None,
                sender_sequence: None,
                expires_at_ms: u64::MAX,
                action: CommandAction::AutoPrompt {
                    parts: vec![PromptPart::Text {
                        text: format!("queued {n}"),
                    }],
                    settings: PromptSettings::unchanged(),
                },
            };
            let result = call(&stack, &ticket, "session_command_submit", json!(command)).await;
            assert_eq!(result["ending"]["kind"], "queued", "{result}");
            let status = call(
                &stack,
                &ticket,
                "session_command_status",
                json!({"address":address,"requestId":id(n),"readVersion":version}),
            )
            .await;
            assert_eq!(status["outcome"]["waitingReason"], why, "{status}");
        }
        assert!(
            !fs::read_to_string(first.join("calls"))
                .expect("calls")
                .contains("session/load")
        );
        if locked {
            while !stack.clock.active_waits().iter().any(|w| {
                w.deadline == stack.clock.monotonic_now() + std::time::Duration::from_millis(100)
            }) {
                tokio::task::yield_now().await;
            }
            stack
                .clock
                .advance(std::time::Duration::from_secs(6))
                .expect("grace");
        }
        drop(hold);
    };
    let move_and_queue = async {
        let moving = switch(505, &b);
        tokio::pin!(moving);
        tokio::select! {biased; ()=during=>{},early=&mut moving=>panic!("switch ended before hold: {early}")}
        moving.await
    };
    let (outcome, ()) = tokio::join!(move_and_queue, external_load);
    if case != MoveCase::RoundTrip {
        assert_eq!(
            outcome["kind"],
            if locked {
                "waitingForLock"
            } else {
                "rolledBack"
            },
            "{outcome}"
        );
        loop {
            let answers = fs::read_to_string(first.join("answers")).expect("source answers");
            if answers
                .lines()
                .filter(|line| *line == format!("{session}:turn one"))
                .count()
                >= 3
            {
                break;
            }
            tokio::task::yield_now().await;
        }
        drop(supervisor);
        stack.stop().await;
        return;
    }
    assert_eq!(outcome["kind"], "switched", "{outcome}");
    loop {
        let queried = stack
            .reader
            .call_as_owner(
                "session_read_load_query",
                &load,
                &ticket,
                &stack.owner_proof(),
            )
            .await
            .expect("query")
            .structured();
        if queried["body"]["state"] == "loaded" {
            break;
        }
        assert_eq!(queried["body"]["state"], "loading", "{queried}");
    }
    assert!(
        fs::read_to_string(second.join("calls"))
            .expect("calls")
            .contains("session/load")
    );
    loop {
        let answers = fs::read_to_string(second.join("answers")).unwrap_or_default();
        if answers.lines().count() >= 2 {
            assert!(
                answers
                    .lines()
                    .all(|line| line == format!("{session}:turn one"))
            );
            break;
        }
        tokio::task::yield_now().await;
    }
    loop {
        let options = call(
            &stack,
            &ticket,
            "session_account_options",
            json!({"address":address,"readVersion":3}),
        )
        .await;
        if options["turnActive"] == false {
            break;
        }
    }
    let back = switch(508, &a).await;
    assert_eq!(back["kind"], "switched", "{back}");
    prompt(&stack, &target, &id(509), "returned").await;
    assert!(Arc::ptr_eq(
        &sibling_owner,
        &supervisor
            .session_door(&sibling)
            .expect("door")
            .existing(&sibling)
            .expect("sibling")
    ));
    prompt(&stack, &sibling, &id(510), "still here").await;
    drop(supervisor);
    stack.stop().await;
}

#[tokio::test]
async fn manual_switch_defer_until_legacy_rollback_finishes() {
    use acp_provider_adapters::antigravity_chat_migration::ChatMigration;
    use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
    let (mut stack, _, [(a, first), (b, second)]) = Box::pin(start(false)).await;
    let chat = chat(&stack, 601, "before crash").await;
    let session = String::from(chat.session_id);
    stack.stop().await;
    let source = a.parse().unwrap();
    let target = b.parse().unwrap();
    let migration = ChatMigration::new(
        stack.work_directory(),
        &[(source, first.clone()), (target, second.clone())].into(),
        source,
        target,
        &session,
        id(605).parse().unwrap(),
    )
    .unwrap();
    let journal = migration.backup(10).await.unwrap();
    let payload = json!({"phase":"Moving","operation":{"request":{"request_id":id(604),"switch_id":id(605),"route":{"Antigravity":{"from":a}},"to":b,"to_label":"second","warnings":[],"timing":"atTurnEnd"},"backup_dir":migration.backup_path(),"journal":journal}});
    let opts = SqliteConnectOptions::new().filename(
        stack
            .collaboration_directory()
            .join("provider-operations.sqlite"),
    );
    let mut db = SqliteConnection::connect_with(&opts).await.unwrap();
    assert_eq!(sqlx::query("UPDATE provider_session_records SET switch_id=?,switch_phase='moving',switch_target_profile_id=?,switch_payload_json=? WHERE target_session_id=?").bind(id(605)).bind(&b).bind(payload.to_string()).bind(&session).execute(&mut db).await.unwrap().rows_affected(),1);
    db.close().await.unwrap();
    Box::pin(boot(&mut stack, true)).await;
    let mut db = SqliteConnection::connect_with(&opts.read_only(true))
        .await
        .unwrap();
    loop {
        let (pin,phase):(String,Option<String>)=sqlx::query_as("SELECT antigravity_account_id,switch_phase FROM provider_session_records WHERE target_session_id=?").bind(&session).fetch_one(&mut db).await.unwrap();
        assert_eq!(pin, a);
        assert_ne!(phase.as_deref(), Some("rollbackPending"));
        if phase.is_none() {
            break;
        }
        tokio::task::yield_now().await;
    }
    let outcome: String = sqlx::query_scalar(
        "SELECT outcome_json FROM session_account_switch_receipts WHERE request_id=?",
    )
    .bind(id(604))
    .fetch_one(&mut db)
    .await
    .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&outcome).unwrap()["kind"],
        "rolledBack"
    );
    db.close().await.unwrap();
    let dir = ".gemini/antigravity-cli/conversations";
    assert!(!second.join(dir).is_symlink());
    stack.stop().await;
    let ticket = Box::pin(boot(&mut stack, true)).await;
    assert!(!second.join(dir).is_symlink());
    assert!(!first.join(dir).is_symlink());
    assert!(first.join(dir).join(format!("{session}.db")).is_file());
    let result = call(
        &stack,
        &ticket,
        "session_account_switch",
        json!({
            "address":stack.address_of(&session),"requestId":id(609),"targetProfileId":b,
            "timing":"atTurnEnd","readVersion":3
        }),
    )
    .await;
    assert_eq!(result["kind"], "switched", "{result}");
    assert!(second.join(dir).join(format!("{session}.db")).is_file());
    stack.stop().await;
}
