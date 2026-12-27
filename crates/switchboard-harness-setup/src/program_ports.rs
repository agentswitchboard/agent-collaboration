//! What the setup asks the programs themselves.

use futures_util::future::BoxFuture;
use router_clock::RuntimeClock;
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};
use tokio::process::Command;

/// Claude writes `~/.claude.json` all the time, so only Claude itself changes it.
pub trait ClaudeServers: Send + Sync {
    /// Adds a server for every folder. The name must be free.
    fn add<'a>(&'a self, name: &'a str, server: &'a Value) -> BoxFuture<'a, Result<(), String>>;
    fn remove<'a>(&'a self, name: &'a str) -> BoxFuture<'a, Result<(), String>>;
}

/// How Codex answers a command under a set of rule files.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CodexDecision {
    Allowed,
    /// It asks first, or refuses.
    HeldBack,
}

pub trait CodexRuleCheck: Send + Sync {
    /// An error is a rule file that Codex cannot read. It then applies none of them.
    fn decide<'a>(
        &'a self,
        rules: &'a [PathBuf],
        command: &'a [&'a str],
    ) -> BoxFuture<'a, Result<CodexDecision, String>>;
}

/// A program that has not answered by then is stopped. Its question is asked again at the next
/// start of the Router.
const ANSWER: Duration = Duration::from_secs(60);

/// One program of the person, run in a home that is given and with nothing else of ours.
#[derive(Clone)]
pub struct Program {
    pub executable: PathBuf,
    pub clock: Arc<dyn RuntimeClock>,
}

impl Program {
    async fn run(
        &self,
        home: &Path,
        environment: &[(&str, &Path)],
        arguments: &[&str],
    ) -> Result<Vec<u8>, String> {
        let mut command = Command::new(&self.executable);
        command
            .args(arguments)
            .env_clear()
            .env("HOME", home)
            .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
            .envs(environment.iter().copied())
            .current_dir(home)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if let Some(user) = std::env::var_os("USER") {
            command.env("USER", user);
        }
        let output = tokio::select! {
            output = command.output() => output.map_err(|error| error.kind().to_string())?,
            () = self.clock.sleep_for(ANSWER) => return Err("it did not answer".to_owned()),
        };
        if output.status.success() {
            return Ok(output.stdout);
        }
        // Its words can name the person's own settings. The exit code says enough.
        Err(match output.status.code() {
            Some(code) => format!("it ended with code {code}"),
            None => "it was stopped".to_owned(),
        })
    }
}

/// `claude mcp` in the person's home.
pub struct ClaudeCommand {
    pub program: Program,
    pub home: PathBuf,
}

impl ClaudeServers for ClaudeCommand {
    fn add<'a>(&'a self, name: &'a str, server: &'a Value) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            let server = server.to_string();
            let arguments = ["mcp", "add-json", "--scope", "user", name, &server];
            self.program
                .run(&self.home, &[], &arguments)
                .await
                .map(drop)
        })
    }
    fn remove<'a>(&'a self, name: &'a str) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            let arguments = ["mcp", "remove", "--scope", "user", name];
            self.program
                .run(&self.home, &[], &arguments)
                .await
                .map(drop)
        })
    }
}

/// For a Mac without Claude's program.
pub struct NoClaude;

impl ClaudeServers for NoClaude {
    fn add<'a>(&'a self, _: &'a str, _: &'a Value) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(std::future::ready(Err(
            "Claude's program is not found".to_owned()
        )))
    }
    fn remove<'a>(&'a self, _: &'a str) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(std::future::ready(Err(
            "Claude's program is not found".to_owned()
        )))
    }
}

/// `codex execpolicy check`. Codex writes into every home it runs in, so it gets one of its
/// own and only the paths of the rule files.
pub struct CodexCommand {
    pub program: Program,
}

impl CodexRuleCheck for CodexCommand {
    fn decide<'a>(
        &'a self,
        rules: &'a [PathBuf],
        command: &'a [&'a str],
    ) -> BoxFuture<'a, Result<CodexDecision, String>> {
        Box::pin(async move {
            let home = tempfile::tempdir().map_err(|error| error.kind().to_string())?;
            let mut arguments = vec!["execpolicy", "check"];
            for rule in rules {
                arguments.push("--rules");
                arguments.push(rule.to_str().ok_or("its path is not text")?);
            }
            arguments.push("--");
            arguments.extend(command);
            let answer = self
                .program
                .run(home.path(), &[("CODEX_HOME", home.path())], &arguments)
                .await?;
            let answer: Value = serde_json::from_slice(&answer)
                .map_err(|_| "it gave an answer that the Router does not know".to_owned())?;
            Ok(
                if answer.get("decision").and_then(Value::as_str) == Some("allow") {
                    CodexDecision::Allowed
                } else {
                    CodexDecision::HeldBack
                },
            )
        })
    }
}
