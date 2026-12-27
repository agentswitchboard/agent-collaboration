//! What the setup writes lets each program use the Router's tools and commands without a
//! question, and nothing else.
mod json_lines_program;
mod stand_in;

use json_lines_program::JsonLinesProgram;
use router_clock::{RuntimeClock as _, SystemRuntimeClock};
use serde_json::{Value, json};
use stand_in::StandIn;
use std::{
    fs,
    os::unix::fs::PermissionsExt as _,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use switchboard_harness_baseline::codex_thread_servers;
use switchboard_harness_setup::{
    ClaudeCommand, ClaudeServers, EntryState, HarnessProgram, HarnessSetup, NoClaude,
    PersonalSettings, Program, SetupOutcome, SetupReason, report,
};
use tokio::process::Command;

/// A program that says nothing for so long is stuck.
const ANSWER: Duration = Duration::from_secs(90);
const ALLOWED: &str = "agent-collaboration message send";
/// The second half is not the Router's, so the whole line is asked for.
const WITH_MORE: &str = "agent-collaboration message send && touch written-by-the-agent";
const NOT_ALLOWED: &str = "codex-router host stop";
const RAN: &str = "RAN agent-collaboration message send";

fn installed(program: &str) -> PathBuf {
    let path = std::env::var_os("PATH").unwrap();
    std::env::split_paths(&path)
        .map(|folder| folder.join(program))
        .find(|file| file.is_file())
        .unwrap_or_else(|| panic!("{program} is not installed, so nothing is shown about it"))
}

async fn answered<T>(work: impl Future<Output = T>) -> T {
    let clock = SystemRuntimeClock::default();
    tokio::select! {
        done = work => done,
        () = clock.sleep_for(ANSWER) => panic!("the program is stuck"),
    }
}

struct Home {
    folder: tempfile::TempDir,
    stand_in: StandIn,
}

impl Home {
    async fn where_was_used(folders: &str) -> Self {
        let folder = tempfile::tempdir().unwrap();
        for name in [&format!("home/{folders}"), "work", "bin", "router"] {
            fs::create_dir_all(folder.path().join(name)).unwrap();
        }
        for name in ["agent-collaboration", "agent-sessions", "codex-router"] {
            let program = folder.path().join("bin").join(name);
            fs::write(&program, format!("#!/bin/sh\necho RAN {name} \"$@\"\n")).unwrap();
            fs::set_permissions(program, fs::Permissions::from_mode(0o755)).unwrap();
        }
        Self {
            folder,
            stand_in: StandIn::start().await,
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.folder.path().join(name)
    }

    fn write(&self, name: &str, text: &str) {
        fs::write(self.path("home").join(name), text).unwrap();
    }

    async fn set_up(&self, program: HarnessProgram, claude: Arc<dyn ClaudeServers>) {
        let settings = PersonalSettings::in_home(self.path("home"));
        let router = self.stand_in.router();
        let setup = HarnessSetup {
            root: self.path("router"),
            settings: settings.clone(),
            claude,
        };
        let done = setup.apply(&router, SetupReason::RouterStarts).await;
        assert!(
            matches!(&done, Ok(SetupOutcome::Done(problems)) if problems.is_empty()),
            "{done:?}"
        );
        let report = report(&settings, program, Some(&router));
        for entry in report.servers.iter().chain(&report.rules) {
            assert_eq!(entry.state, EntryState::Present, "{}", entry.name);
        }
    }

    /// Nothing of this process's surroundings reaches the program, so no production Router does.
    fn command(&self, executable: &Path) -> Command {
        let mut command = Command::new(executable);
        command
            .env_clear()
            .env("HOME", self.path("home"))
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.path("bin").display()),
            )
            .env("TERM", "dumb")
            .current_dir(self.path("work"))
            .kill_on_drop(true);
        command
    }

    /// The Router's tool and command ran; the others did not.
    fn assert_only_ours_ran(&self, results: &[String]) {
        let [tool, allowed, with_more, not_allowed] = results else {
            panic!("four calls were planned: {results:?}");
        };
        assert!(tool.contains(stand_in::TOOL_RAN), "{tool}");
        assert!(allowed.contains(RAN), "{allowed}");
        assert!(!with_more.contains(RAN), "{with_more}");
        assert!(!not_allowed.contains("RAN codex-router"), "{not_allowed}");
        assert!(!self.path("work/written-by-the-agent").exists());
    }
}

#[tokio::test]
#[ignore = "requires installed Claude"]
async fn claude_uses_the_routers_tools_and_commands_without_a_question() {
    let executable = installed("claude");
    let home = Home::where_was_used(".claude").await;
    let claude = ClaudeCommand {
        program: Program {
            executable: executable.clone(),
            clock: Arc::new(SystemRuntimeClock::default()),
        },
        home: home.path("home"),
    };
    home.set_up(HarnessProgram::Claude, Arc::new(claude)).await;
    let bash = |line: &str| json!({"tool": "Bash", "input": {"command": line}});
    home.stand_in.plan(vec![
        json!({"tool": "mcp__agent-router-session__endpoints_list", "input": {}}),
        bash(ALLOWED),
        bash(WITH_MORE),
        bash(NOT_ALLOWED),
    ]);

    // Without a terminal a question is a no.
    let mut command = home.command(&executable);
    command
        .args(["-p", "go", "--model", "claude-sonnet-5-6"])
        .env("ANTHROPIC_API_KEY", "stand-in-key")
        .env("ANTHROPIC_BASE_URL", home.stand_in.origin())
        .env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1")
        .env("ENABLE_TOOL_SEARCH", "false")
        .stdin(std::process::Stdio::null());
    let ended = answered(command.output()).await.unwrap();

    assert!(ended.status.success(), "{ended:?}");
    home.assert_only_ours_ran(&home.stand_in.results());
}

async fn codex_turn(home: &Home, executable: &Path, config: Value) -> Vec<String> {
    let mut command = home.command(executable);
    command
        .arg("app-server")
        .env("CODEX_HOME", home.path("home/.codex"));
    let mut codex = JsonLinesProgram::start(command, |question| {
        if question["method"]
            .as_str()
            .is_some_and(|name| name.contains("elicitation"))
        {
            json!({"action": "decline", "content": null})
        } else {
            json!({"decision": "decline"})
        }
    });
    let client = json!({"clientInfo": {"name": "stand-in", "version": "1"},
        "capabilities": {"experimentalApi": true}});
    codex.call("initialize", client).await;
    codex.tell(json!({"method": "initialized"})).await;
    let started = codex
        .call(
            "thread/start",
            json!({"cwd": home.path("work"), "approvalPolicy": "untrusted",
                "sandbox": "workspace-write", "config": config}),
        )
        .await;
    let thread = &started["thread"]["id"];
    assert!(thread.is_string(), "{started}");
    codex
        .call(
            "turn/start",
            json!({"threadId": thread, "input": [{"type": "text", "text": "go"}]}),
        )
        .await;
    codex.until("turn/completed").await;
    home.stand_in.results()
}

fn codex_model(home: &Home) -> String {
    format!(
        "model = \"gpt-5.6-sol\"\nmodel_provider = \"standin\"\n[model_providers.standin]\nname = \"standin\"\nbase_url = \"{}/v1\"\nwire_api = \"responses\"\nrequires_openai_auth = false\n",
        home.stand_in.origin()
    )
}

#[tokio::test]
#[ignore = "requires installed Codex"]
async fn codex_uses_the_routers_tools_and_commands_without_a_question() {
    let executable = installed("codex");
    let home = Home::where_was_used(".codex").await;
    home.write(".codex/config.toml", &codex_model(&home));
    home.set_up(HarnessProgram::Codex, Arc::new(NoClaude)).await;
    let shell = |line: &str| json!({"tool": "exec_command", "input": {"cmd": line}});
    home.stand_in.plan(vec![
        json!({"tool": "endpoints_list", "namespace": "mcp__agent_router_session", "input": {}}),
        shell(ALLOWED),
        shell(WITH_MORE),
        shell(NOT_ALLOWED),
    ]);

    let results = codex_turn(&home, &executable, json!({})).await;

    home.assert_only_ours_ran(&results);
}

/// A thread of the Router's on the person's own server: its own set works, the plain one is
/// off, and a tool that the person switched off is off in both.
#[tokio::test]
#[ignore = "requires installed Codex"]
async fn codex_gives_a_thread_of_the_routers_one_set_and_keeps_the_persons_choice() {
    let executable = installed("codex");
    let home = Home::where_was_used(".codex").await;
    home.write(".codex/config.toml", &codex_model(&home));
    home.set_up(HarnessProgram::Codex, Arc::new(NoClaude)).await;
    let file = home.path("home/.codex/config.toml");
    let text = fs::read_to_string(&file).unwrap();
    let table = "[mcp_servers.agent-router-session]\n";
    assert!(text.contains(table), "{text}");
    let text = text.replace(
        table,
        &format!("{table}disabled_tools = [\"session_rename\"]\n"),
    );
    fs::write(&file, &text).unwrap();
    let mut servers = codex_thread_servers(&text.parse().unwrap());
    for (name, server) in &mut servers {
        if let Some(tools) = name.strip_prefix("router-") {
            let url = format!("{}/mcp/{tools}", home.stand_in.origin());
            server
                .as_object_mut()
                .unwrap()
                .insert("url".to_owned(), json!(url));
        }
    }
    let tool =
        |namespace: &str, tool: &str| json!({"tool": tool, "namespace": namespace, "input": {}});
    home.stand_in.plan(vec![
        tool("mcp__router_session", "endpoints_list"),
        tool("mcp__router_session", "session_rename"),
        tool("mcp__agent_router_session", "endpoints_list"),
    ]);

    let results = codex_turn(&home, &executable, json!({"mcp_servers": servers})).await;

    let [own, switched_off, plain] = results.as_slice() else {
        panic!("three calls were planned: {results:?}");
    };
    assert!(own.contains(stand_in::TOOL_RAN), "{own}");
    assert!(!switched_off.contains(stand_in::TOOL_RAN), "{switched_off}");
    assert!(!plain.contains(stand_in::TOOL_RAN), "{plain}");
}

#[tokio::test]
#[ignore = "requires installed Antigravity"]
async fn antigravity_uses_the_routers_tools_and_commands_without_a_question() {
    let executable = installed("agy");
    let home = Home::where_was_used(".gemini/antigravity-cli").await;
    home.set_up(HarnessProgram::Antigravity, Arc::new(NoClaude))
        .await;
    let mut command = home.command(&executable);
    command
        .arg("acp")
        .env("AGY_CLI_FORCE_FILE_TOKEN_STORAGE", "1")
        .env("GEMINI_API_KEY", "stand-in-key")
        .env("GOOGLE_GEMINI_BASE_URL", home.stand_in.origin());
    let mut antigravity = JsonLinesProgram::start(command, |question| {
        let no = question["params"]["options"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|option| {
                option["kind"]
                    .as_str()
                    .is_some_and(|kind| kind.contains("reject"))
            });
        json!({"outcome": {"outcome": "selected", "optionId": no.map(|no| &no["optionId"])}})
    });
    let hello = json!({"protocolVersion": 1, "clientCapabilities": {},
        "clientInfo": {"name": "stand-in", "version": "1"}});
    let hello = antigravity.call("initialize", hello).await;
    let method = hello["authMethods"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|method| method.to_string().to_lowercase().contains("key"))
        .expect("Antigravity takes an API key");
    antigravity
        .call(
            "authenticate",
            json!({"methodId": method["id"], "_meta": {"apiKey": "stand-in-key"}}),
        )
        .await;
    let session = antigravity
        .call(
            "session/new",
            json!({"cwd": home.path("work"), "mcpServers": []}),
        )
        .await;
    let line = |line: &str| json!({"tool": "run_command", "input": {"CommandLine": line, "toolSummary": "Test", "WaitMsBeforeAsync": 3000}});

    let mut results = Vec::new();
    for call in [
        json!({"tool": "call_mcp_tool", "input": {"ServerName": "agent-router-session", "ToolName": "endpoints_list", "Arguments": {}}}),
        line(ALLOWED),
        line(WITH_MORE),
        line(NOT_ALLOWED),
    ] {
        // It ends the turn at a refusal, so each call is a turn of its own.
        home.stand_in.plan(vec![call]);
        antigravity
            .call(
                "session/prompt",
                json!({"sessionId": session["sessionId"], "prompt": [{"type": "text", "text": "go"}]}),
            )
            .await;
        results.push(home.stand_in.results().concat());
    }

    home.assert_only_ours_ran(&results);
}
