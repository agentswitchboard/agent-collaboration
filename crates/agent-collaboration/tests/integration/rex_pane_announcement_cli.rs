//! Every command that a chat runs in Rex tells the Router its pane when it is done, whatever the
//! command is and however it ends.
use std::{
    io::{Read as _, Write as _},
    os::unix::net::UnixListener,
    process::{Command, Stdio},
};

const BLOCK: &str = "block:019f0000-0000-7000-8000-000000000001";

/// The first word of each command that the program's own help names.
fn command_groups() -> std::collections::BTreeSet<String> {
    agent_collaboration::command_help()
        .lines()
        .filter_map(|line| line.strip_prefix("  "))
        .filter(|line| line.starts_with(|first: char| first.is_ascii_lowercase()))
        .filter_map(|line| line.split_whitespace().next())
        .map(str::to_owned)
        .collect()
}

#[test]
fn every_command_group_names_the_pane_of_the_chat() {
    let groups = command_groups();
    for known in ["message", "skill", "whoami", "thread", "wake", "approval"] {
        assert!(groups.contains(known), "{known} is missing in {groups:?}");
    }
    let root = tempfile::Builder::new()
        .prefix("sock-")
        .tempdir_in("/tmp")
        .unwrap();
    let router = UnixListener::bind(root.path().join("host.sock")).unwrap();
    let mut silent = Vec::new();
    for group in &groups {
        let mut command = Command::new(env!("CARGO_BIN_EXE_agent-collaboration"))
            .args([group.as_str(), "--no-such-option"])
            .env_clear()
            .env("HOME", root.path())
            .env("CODEX_ROUTER_DEBUG_ROUTER_ROOT", root.path())
            .env("REX_SERVER", "unix:///tmp/work/s")
            .env("REX_BLOCK", BLOCK)
            .env("CLAUDE_CODE_SESSION_ID", "chat-1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let answer = router.try_clone().unwrap();
        // The command waits for our answer, so it has not ended before we read what it says.
        let told = std::thread::spawn(move || {
            let (mut stream, _) = answer.accept().unwrap();
            let mut told = String::new();
            let read = stream.read_to_string(&mut told);
            let _closed = stream.write_all(b"\n");
            read.map(|_| told)
        });
        command.wait().unwrap();
        // Ends the wait when the command said nothing. An empty message then stands for it.
        drop(std::os::unix::net::UnixStream::connect(root.path().join("host.sock")).unwrap());
        let told = told.join().unwrap().unwrap();
        router.set_nonblocking(true).unwrap();
        while router.accept().is_ok() {}
        router.set_nonblocking(false).unwrap();
        if !(told.contains("bind_rex_surface") && told.contains(BLOCK) && told.contains("chat-1")) {
            silent.push(group);
        }
    }
    assert!(silent.is_empty(), "these say nothing: {silent:?}");
}
