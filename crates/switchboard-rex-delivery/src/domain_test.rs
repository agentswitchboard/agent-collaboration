use super::{
    Foreground, RexBlockId, RexInstanceId, RexInteractiveHarness as Harness, RexNudgeKind,
    RexServerUri, RexSessionId, VerifiedRexBinding, VerifiedRexTarget,
};

#[test]
fn rex_harness_parses_only_exact_admission_names() {
    for (name, expected) in [
        ("antigravity", Harness::Antigravity),
        ("claude", Harness::Claude),
        ("codex", Harness::Codex),
        ("cursor", Harness::Cursor),
    ] {
        assert_eq!(Harness::parse(name), Some(expected));
    }
    for other in [
        "",
        "agy",
        "agent",
        "node",
        "Claude",
        "claude-local",
        "codex ",
        "unknown",
    ] {
        assert_eq!(Harness::parse(other), None, "{other:?}");
    }
}

#[test]
fn strict_local_uris_and_interpreter_allowlist() {
    let uri = RexServerUri::parse("unix:///Library/Application%20Support/rex.sock").unwrap();
    assert_eq!(
        uri.path.to_str(),
        Some("/Library/Application Support/rex.sock")
    );
    for corrupt in [
        "tcp://host",
        "unix://remote/path",
        "unix://relative",
        "unix:///a/%2e%2e/b",
        "unix:///a/../b",
        "unix:///%00",
        "unix:///%GG",
        "unix:///%ff",
        "unix:///%",
    ] {
        assert!(RexServerUri::parse(corrupt).is_none());
    }
    for (harness, name) in [
        (Harness::Claude, "claude"),
        (Harness::Codex, "codex"),
        (Harness::Cursor, "cursor"),
        (Harness::Antigravity, "agy"),
    ] {
        assert!(harness.accepts(&running(name, None, None)));
        for interpreter in ["node", "bun"] {
            assert_eq!(
                harness.accepts(&running(
                    interpreter,
                    None,
                    Some(&format!("/bin/{name}.js"))
                )),
                harness != Harness::Antigravity
            );
            assert!(!harness.accepts(&running(
                interpreter,
                None,
                Some(&format!("/{name}/other.js"))
            )));
        }
        for shell in [
            "sh", "bash", "zsh", "fish", "dash", "ksh", "csh", "tcsh", "nu", "pwsh", "login", "su",
            "sudo", "vim", "less",
        ] {
            assert!(!harness.accepts(&running(shell, None, Some(name))));
        }
    }
    for kind in [
        RexNudgeKind::Inbox,
        RexNudgeKind::Approval,
        RexNudgeKind::Combined,
    ] {
        assert!(
            kind.text().starts_with(": ")
                && kind
                    .text()
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b" .:-".contains(&b))
        );
    }
}

fn running(name: &str, path: Option<&str>, script: Option<&str>) -> Foreground {
    Foreground {
        pid: 40,
        user_id: 501,
        name: name.into(),
        path: path.map(str::to_owned),
        script: script.map(str::to_owned),
    }
}
#[test]
fn a_versioned_program_is_known_by_the_file_that_runs() {
    let claude = "/Users/tester/.local/share/claude/versions/2.1.358";
    let cursor = "/Users/tester/.local/share/cursor-agent/versions/2026.12.15-99da7c2";
    let node = format!("{cursor}/node");
    let script = format!("{cursor}/index.js");
    assert!(Harness::Claude.accepts(&running("2.1.358", Some(claude), None)));
    assert!(Harness::Cursor.accepts(&running("node", Some(&node), Some(&script))));
    for (harness, name, path, script) in [
        // Rex could not read the file, or it lies elsewhere.
        (Harness::Claude, "2.1.358", None, None),
        (
            Harness::Claude,
            "2.1.358",
            Some("/tmp/versions/2.1.358"),
            None,
        ),
        (
            Harness::Claude,
            "2.1.358",
            Some("/tmp/claude/2.1.358"),
            None,
        ),
        (Harness::Codex, "2.1.358", Some(claude), None),
        (Harness::Cursor, "node", Some(node.as_str()), None),
        (
            Harness::Cursor,
            "node",
            Some(node.as_str()),
            Some("/tmp/index.js"),
        ),
        (
            Harness::Cursor,
            "node",
            Some("/usr/local/bin/node"),
            Some(script.as_str()),
        ),
        (
            Harness::Claude,
            "node",
            Some(node.as_str()),
            Some(script.as_str()),
        ),
    ] {
        assert!(
            !harness.accepts(&running(name, path, script)),
            "{name} {path:?} {script:?}"
        );
    }
}

#[test]
fn an_antigravity_that_updated_itself_is_known_by_its_renamed_file() {
    for (name, known) in [
        ("agy", true),
        ("agy.1797923265683810000.old", true),
        ("agy.1.old", true),
        ("agy.old", false),
        ("agy..old", false),
        ("agy.1a.old", false),
        ("agy.\u{661}.old", false),
        ("agy.1.old.old", false),
        ("agy.1.new", false),
        ("agy.1", false),
        ("xagy.1.old", false),
        (" agy.1.old", false),
    ] {
        let file = format!("/Users/tester/.local/bin/{name}");
        assert_eq!(
            Harness::Antigravity.accepts(&running(name, Some(&file), None)),
            known,
            "{name}"
        );
        assert!(!Harness::Claude.accepts(&running(name, Some(&file), None)));
    }
}

#[test]
fn a_cursor_version_that_was_hidden_is_known_without_its_script() {
    let versions = "/Users/tester/.local/share/cursor-agent/versions";
    let hidden = format!("{versions}/.v1/node");
    let other = "/tmp/other.js";
    for (path, script, known) in [
        (hidden.clone(), None, true),
        (hidden, Some(other), false),
        (format!("{versions}/v1/node"), None, false),
        ("/tmp/versions/.v1/node".to_owned(), None, false),
    ] {
        let program = running("node", Some(&path), script);
        assert_eq!(
            Harness::Cursor.accepts(&program),
            known,
            "{path} {script:?}"
        );
    }
}

#[test]
fn a_bound_program_whose_file_was_deleted_still_runs_but_another_one_does_not() {
    let bound = |harness, program_name: &str| VerifiedRexBinding {
        binding_id: uuid::Uuid::nil(),
        target: VerifiedRexTarget {
            server: RexServerUri::parse("unix:///private/rex.sock").unwrap(),
            rex_block_id: RexBlockId::parse("block:019f0000-0000-7000-8000-000000000001").unwrap(),
        },
        harness,
        rex_session_id: RexSessionId("session:1".into()),
        rex_instance_id: RexInstanceId(uuid::Uuid::nil()),
        harness_pid: 40,
        harness_started_at_ms: 1,
        program_name: program_name.into(),
        owner_uid: 501,
        bound_at_ms: 1,
    };
    let claude = bound(Harness::Claude, "2.1.358");
    let cursor = bound(Harness::Cursor, "node");
    // What Rex says of a running file that is gone: the system's name and no path.
    assert!(claude.still_runs(&running("2.1.358", None, None)));
    assert!(cursor.still_runs(&running("node", None, None)));
    assert!(bound(Harness::Antigravity, "agy").still_runs(&running("agy.123.old", None, None)));
    for (binding, name, path) in [
        (&claude, "2.1.359", None),
        (&claude, "zsh", None),
        (&claude, "2.1.358", Some("/tmp/2.1.358")),
        (&cursor, "node", Some("/usr/local/bin/node")),
        (&bound(Harness::Codex, "zsh"), "zsh", None),
    ] {
        assert!(
            !binding.still_runs(&running(name, path, None)),
            "{name} {path:?}"
        );
    }
}

#[test]
fn only_inconclusive_checks_leave_a_pane_claim() {
    use super::RexUnavailableReason::*;
    for reason in [
        InvalidSocketPermissions,
        RexBinaryMissing,
        ServerUnreachable,
        Timeout,
        RexTooOld,
        AdmissionUnknown,
        OpenChatUnknown,
        ProcessUnknown,
        ProtocolError("reply"),
        ProtocolError("error reply"),
        ProtocolError("listeners"),
    ] {
        assert!(reason.leaves_presence_uncertain(), "{reason:?}");
    }
    for reason in [
        FeatureDisabled,
        NoBinding,
        ServerRestarted,
        BlockClosed,
        NonTerminalBlock,
        LineLeftUnsent,
        QueueFull,
        NotAdmitted,
        InvalidPeer,
        OtherProgramInPane,
        ChatNotInPane,
        OtherChatOpen,
        OpenInAnotherPane,
        ProtocolError("REX_SERVER"),
        ProtocolError("REX_BLOCK"),
    ] {
        assert!(!reason.leaves_presence_uncertain(), "{reason:?}");
    }
}
