//! What the local listener offers to real programs, by the programs they stand below. Each one
//! is a link to this test's own file under the name of a real program; each starts the next,
//! and the last one asks for the tools.

use super::Listeners;
use collaboration_protocol::McpEndpoint;
use std::{
    io::{Read as _, Write as _},
    net::TcpStream,
    path::Path,
    process::Command,
};

const FOLDER: &str = "STARTED_PROGRAMS_FOLDER";
const STILL_TO_START: &str = "STARTED_PROGRAMS_STILL_TO_START";
const ADDRESS: &str = "STARTED_PROGRAMS_ADDRESS";
const CREDENTIAL: &str = "STARTED_PROGRAMS_CREDENTIAL";
const ANSWER: &str = "answer";
const SHELL: &str = "sh";

/// The command that starts the first of `programs`, which then starts the others.
fn starting(folder: &Path, programs: &[&str]) -> Command {
    let (first, others) = programs.split_first().expect("a program");
    if *first == SHELL {
        let next = starting(folder, others);
        let mut shell = Command::new("/bin/sh");
        // Its last command is `exit`, so it stays while the program runs.
        shell.args(["-c", "\"$0\" \"$@\"; exit $?"]);
        shell.arg(next.get_program()).args(next.get_args());
        for (name, value) in next.get_envs() {
            shell.env(name, value.expect("only set variables"));
        }
        return shell;
    }
    let module = module_path!().split_once("::").expect("crate").1;
    let mut command = Command::new(folder.join(first));
    command
        .args([
            &format!("{module}::one_of_the_started_programs"),
            "--exact",
            "--ignored",
            "--nocapture",
        ])
        .env(FOLDER, folder)
        .env(STILL_TO_START, others.join(","));
    command
}

#[test]
#[ignore = "started by the test below under the name of a real program"]
fn one_of_the_started_programs() {
    let folder = std::env::var_os(FOLDER).expect("the folder of the programs");
    let folder = Path::new(&folder);
    let others = std::env::var(STILL_TO_START).expect("the other programs");
    let others: Vec<_> = others.split(',').filter(|name| !name.is_empty()).collect();
    if !others.is_empty() {
        let ended = starting(folder, &others).status().expect("started");
        assert!(ended.success(), "{others:?}: {ended}");
        return;
    }
    let address = std::env::var(ADDRESS).expect("the listener's address");
    let credential = std::env::var(CREDENTIAL)
        .map(|credential| format!("Authorization: {credential}\r\n"))
        .unwrap_or_default();
    let body = r#"{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}"#;
    let request = format!(
        "POST {} HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n{credential}\
         Accept: application/json, text/event-stream\r\nContent-Type: application/json\r\n\
         MCP-Protocol-Version: 2025-11-25\r\nContent-Length: {}\r\n\r\n{body}",
        McpEndpoint::Session.path(),
        body.len()
    );
    let mut stream = TcpStream::connect(address).expect("the listener");
    stream.write_all(request.as_bytes()).expect("request");
    let mut answer = String::new();
    stream.read_to_string(&mut answer).expect("answer");
    std::fs::write(folder.join(ANSWER), answer).expect("kept answer");
}

#[tokio::test]
async fn the_local_listener_offers_nothing_to_a_session_that_a_router_started() {
    let listeners = Listeners::start().await;
    let credential = Some(listeners.session_credential.as_str());
    let own_file = std::env::current_exe().expect("this test's file");

    for (programs, credential, is_offered) in [
        (&["codex-router", "agy"][..], None, false),
        // Antigravity serves each session in a process of its own, below the one the Router started.
        (&["codex-router", "agy", "agy"][..], None, false),
        (&["codex-router", "node", "claude"][..], None, false),
        (&["codex-router", "agy"][..], credential, true),
        (&["codex-router", "agy", "agy"][..], credential, true),
        // A person's own chat in the Codex server that all chats share.
        (&["codex-router", "codex"][..], None, true),
        // Programs that an agent starts.
        (&["codex-router", SHELL, "agy"][..], None, true),
        (&["codex-router", "agy", "agy", "agy"][..], None, true),
        (
            &["codex-router", "agy", "agy", SHELL, "agy"][..],
            None,
            true,
        ),
        (&["codex-router", "codex", SHELL, "agy"][..], None, true),
        // A person's own chat.
        (&["agy"][..], None, true),
    ] {
        let folder = tempfile::tempdir().expect("folder");
        for name in programs.iter().filter(|name| **name != SHELL) {
            let link = folder.path().join(name);
            if !link.exists() {
                std::fs::hard_link(&own_file, link).expect("a link to this test's file");
            }
        }
        let mut command = starting(folder.path(), programs);
        command.env(ADDRESS, listeners.local.to_string());
        if let Some(credential) = credential {
            command.env(CREDENTIAL, credential);
        }

        let ended = tokio::process::Command::from(command).status().await;

        let ended = ended.expect("started");
        assert!(ended.success(), "{programs:?}: {ended}");
        let answer =
            std::fs::read_to_string(folder.path().join(ANSWER)).expect("the last program asked");
        let (status, is_as_expected) = if is_offered {
            ("HTTP/1.1 200 ", answer.contains("\"endpoints_list\""))
        } else {
            ("HTTP/1.1 404 ", answer.contains("as router-session, "))
        };
        assert!(
            answer.starts_with(status) && is_as_expected,
            "{programs:?} was offered: {answer}"
        );
    }
    listeners.stop().await;
}
