//! A session that the Router starts beside the person's own settings has each of the Router's
//! tools once, in the programs that are installed here.
mod json_lines_program;

use codex_router_test_support::stand_in_model::{StandInModel, TOOL_RAN};
use json_lines_program::JsonLinesProgram;
use router_clock::{RuntimeClock as _, SystemRuntimeClock};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};
use switchboard_harness_baseline::{RouterTools, codex_thread_servers};
use switchboard_harness_setup::{PersonalSettings, plain_claude_servers};
use tokio::process::Command;

/// A program that says nothing for so long is stuck.
const ANSWER: Duration = Duration::from_secs(90);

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
    stand_in: StandInModel,
}

impl Home {
    async fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        for name in ["home/.claude", "home/.codex", "work"] {
            fs::create_dir_all(folder.path().join(name)).unwrap();
        }
        Self {
            folder,
            stand_in: StandInModel::start().await,
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.folder.path().join(name)
    }

    fn url(&self, tools: RouterTools) -> String {
        let path = tools.session_server().trim_start_matches("router-");
        format!("{}/mcp/{path}", self.stand_in.origin())
    }

    /// Nothing of this process's surroundings reaches the program, so no production Router and
    /// no setting of the person's does.
    fn command(&self, executable: &Path) -> Command {
        let mut command = Command::new(executable);
        command
            .env_clear()
            .env("HOME", self.path("home"))
            .env("PATH", "/usr/bin:/bin")
            .env("TERM", "dumb")
            .current_dir(self.path("work"))
            .kill_on_drop(true);
        command
    }
}

/// One turn of a session with the session set, started without the servers `denied`.
async fn claude_turn(home: &Home, denied: &[String], tool: &str) -> (Vec<String>, Vec<String>) {
    let own: serde_json::Map<_, _> = RouterTools::ALL
        .into_iter()
        .map(|tools| {
            let server = json!({"type": "http", "url": home.url(tools)});
            (tools.session_server().to_owned(), server)
        })
        .collect();
    let denied: Vec<_> = denied
        .iter()
        .map(|name| json!({"serverName": name}))
        .collect();
    home.stand_in.plan(vec![json!({"tool": tool, "input": {}})]);
    let mut command = home.command(&installed("claude"));
    // Without a terminal a question is a no.
    command
        .args(["-p", "go", "--model", "claude-sonnet-5-6"])
        .args(["--mcp-config", &json!({"mcpServers": own}).to_string()])
        .args([
            "--settings",
            &json!({"deniedMcpServers": denied}).to_string(),
        ])
        .args(["--allowedTools", tool])
        .env("ANTHROPIC_API_KEY", "stand-in-key")
        .env("ANTHROPIC_BASE_URL", home.stand_in.origin())
        .env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1")
        .env("ENABLE_TOOL_SEARCH", "false")
        .stdin(std::process::Stdio::null());
    let ended = answered(command.output()).await.unwrap();
    assert!(ended.status.success(), "{ended:?}");
    let mut offered = home.stand_in.offered();
    offered.retain(|name| name.ends_with("__endpoints_list"));
    offered.sort();
    (offered, home.stand_in.results())
}

#[tokio::test]
#[ignore = "requires installed Claude"]
async fn claude_has_each_tool_once_and_keeps_the_persons_own_server() {
    // Arrange: two plain servers, one of the person's own under the third name, and one that the
    // person denies. Claude adds the denials up.
    let home = Home::new().await;
    let own = format!("{}/the-persons-own", home.stand_in.origin());
    let settings = json!({"mcpServers": {
        "agent-router-session": {"type": "http", "url": home.url(RouterTools::Session)},
        "agent-router-coordination": {"type": "http", "url": home.url(RouterTools::Coordination)},
        "agent-router-workspace": {"type": "http", "url": own},
        "denied-by-the-person": {"type": "http", "url": own}
    }});
    fs::write(home.path("home/.claude.json"), settings.to_string()).unwrap();
    let denials = json!({"deniedMcpServers": [{"serverName": "denied-by-the-person"}]});
    fs::write(home.path("home/.claude/settings.json"), denials.to_string()).unwrap();
    let denied = plain_claude_servers(&PersonalSettings::in_home(home.path("home")));
    let tool = "mcp__router-session__endpoints_list";

    // Act
    let (before, _) = claude_turn(&home, &[], tool).await;
    let (after, results) = claude_turn(&home, &denied, tool).await;

    // Assert
    let named = |servers: &[&str]| -> Vec<String> {
        let name = |server| format!("mcp__{server}__endpoints_list");
        servers.iter().map(name).collect()
    };
    let session_set = ["router-coordination", "router-session", "router-workspace"];
    let mut both = named(&[
        "agent-router-coordination",
        "agent-router-session",
        "agent-router-workspace",
    ]);
    both.extend(named(&session_set));
    assert_eq!(before, both, "the fault is not shown any more");
    let mut once = named(&["agent-router-workspace"]);
    once.extend(named(&session_set));
    assert_eq!(after, once);
    let [result] = results.as_slice() else {
        panic!("one call was planned: {results:?}");
    };
    assert!(result.contains(TOOL_RAN), "{result}");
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

/// A thread of the Router's on the person's own server: its own set works, the plain one is
/// off, and a tool that the person switched off is off in both.
#[tokio::test]
#[ignore = "requires installed Codex"]
async fn codex_gives_a_thread_of_the_routers_one_set_and_keeps_the_persons_choice() {
    // Arrange
    let executable = installed("codex");
    let home = Home::new().await;
    let mut text = format!(
        "model = \"gpt-5.6-sol\"\nmodel_provider = \"standin\"\n[model_providers.standin]\nname = \"standin\"\nbase_url = \"{}/v1\"\nwire_api = \"responses\"\nrequires_openai_auth = false\n",
        home.stand_in.origin()
    );
    for tools in RouterTools::ALL {
        text += &format!(
            "[mcp_servers.{}]\nurl = \"{}\"\ndefault_tools_approval_mode = \"approve\"\ndisabled_tools = [\"session_rename\"]\n",
            tools.plain_server(),
            home.url(tools)
        );
    }
    fs::write(home.path("home/.codex/config.toml"), &text).unwrap();
    let with_own_servers = |mut servers: serde_json::Map<String, Value>| {
        for tools in RouterTools::ALL {
            let own = servers
                .entry(tools.session_server())
                .or_insert_with(|| json!({}));
            own["url"] = json!(home.url(tools));
        }
        json!({"mcp_servers": servers})
    };
    let tool =
        |namespace: &str, tool: &str| json!({"tool": tool, "namespace": namespace, "input": {}});

    // Act
    home.stand_in
        .plan(vec![tool("mcp__agent_router_session", "endpoints_list")]);
    let before = codex_turn(&home, &executable, with_own_servers(serde_json::Map::new())).await;
    home.stand_in.plan(vec![
        tool("mcp__router_session", "endpoints_list"),
        tool("mcp__router_session", "session_rename"),
        tool("mcp__agent_router_session", "endpoints_list"),
    ]);
    let settings = codex_thread_servers(&text.parse().unwrap());
    let after = codex_turn(&home, &executable, with_own_servers(settings)).await;

    // Assert
    let ran = |results: &[String]| -> Vec<bool> {
        let ran = |result: &String| result.contains(TOOL_RAN);
        results.iter().map(ran).collect()
    };
    assert_eq!(ran(&before), [true], "the fault is not shown any more");
    assert_eq!(ran(&after), [true, false, false], "{after:?}");
}
