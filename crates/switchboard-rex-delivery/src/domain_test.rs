use super::{RexInteractiveHarness as Harness, RexNudgeKind, RexServerUri};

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
        assert!(harness.accepts(name, None));
        for interpreter in ["node", "bun"] {
            assert_eq!(
                harness.accepts(interpreter, Some(&format!("/bin/{name}.js"))),
                harness != Harness::Antigravity
            );
            assert!(!harness.accepts(interpreter, Some(&format!("/{name}/other.js"))));
        }
        for shell in [
            "sh", "bash", "zsh", "fish", "dash", "ksh", "csh", "tcsh", "nu", "pwsh", "login", "su",
            "sudo", "vim", "less",
        ] {
            assert!(!harness.accepts(shell, Some(name)));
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
