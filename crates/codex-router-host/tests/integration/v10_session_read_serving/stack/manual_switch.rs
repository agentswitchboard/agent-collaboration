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

async fn start() -> (V10Stack, String, [(String, PathBuf); 2]) {
    let clock = Arc::new(ManualClock::new(EPOCH.parse().expect("epoch")));
    // The managed profiles must live under the Router root and outside Darwin's /tmp.
    let mut stack = V10Stack::prepare_sessions_in(
        Exposure::LoopbackOnly,
        StackSessions::DailyCommands,
        clock.clone(),
        &std::env::temp_dir(),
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
    let mut binding =
        ExternalProviderLaunchBinding::antigravity(root.join("agy"), vec!["acp".into()])
            .expect("binding")
            .with_mcp_stdio_bridge(McpStdioBridge {
                executable: PathBuf::from("/fixture/bin/codex-router"),
                arguments: vec!["mcp-stdio-bridge".into()],
            });
    binding.antigravity_root = Some(root.to_owned());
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
    (stack, ticket, rows.try_into().expect("two profiles"))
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
    let (mut stack, ticket, [(a, first), (b, second)]) = Box::pin(start()).await;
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
                side_lease_id: None,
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
