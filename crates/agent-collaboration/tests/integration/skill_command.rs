//! `agent-collaboration skill` as the compiled program, in homes of their own.
#![expect(
    clippy::expect_used,
    clippy::indexing_slicing,
    reason = "Invalid test fixtures must fail immediately."
)]
use serde_json::Value;
use std::{fs, os::unix::fs::symlink, path::Path, process::Output};

const PLACES: [(&str, &str); 4] = [
    (".claude", ".claude/skills"),
    (".codex", ".codex/skills"),
    (".gemini/antigravity-cli", ".gemini/config/skills"),
    (".cursor", ".cursor/skills"),
];

struct Mac(tempfile::TempDir);

impl Mac {
    fn new() -> Self {
        let mac = Self(tempfile::tempdir().expect("a Mac"));
        for (used, _) in PLACES {
            fs::create_dir_all(mac.0.path().join(used)).expect("a program was used");
        }
        fs::create_dir(mac.0.path().join(".codex-router-debug")).expect("Router folder");
        mac
    }

    fn run_in(home: &Path, arguments: &[&str]) -> Output {
        std::process::Command::new(env!("CARGO_BIN_EXE_agent-collaboration"))
            .arg("skill")
            .args(arguments)
            .env_clear()
            .env("HOME", home)
            // They lead a managed session into its account, and are not for this.
            .env("CODEX_HOME", home.join("elsewhere"))
            .env("CLAUDE_CONFIG_DIR", home.join("elsewhere"))
            .output()
            .expect("the program runs")
    }

    fn told(&self, arguments: &[&str]) -> String {
        let output = Self::run_in(self.0.path(), arguments);
        assert!(output.status.success(), "{arguments:?}: {output:?}");
        String::from_utf8(output.stdout).expect("text")
    }

    fn states(&self) -> (Value, Vec<String>) {
        let status: Value = serde_json::from_str(&self.told(&["status", "--json"])).expect("JSON");
        let skills = status["skills"].as_array().expect("skills").iter();
        let states = skills
            .map(|skill| skill["state"].as_str().expect("a state").to_owned())
            .collect();
        (status["enabled"].clone(), states)
    }

    fn file(&self, program: usize) -> std::path::PathBuf {
        let (_, skills) = PLACES[program];
        self.0
            .path()
            .join(skills)
            .join("agent-collaboration/SKILL.md")
    }
}

#[test]
fn the_skill_goes_in_shows_and_comes_out_and_a_persons_own_stays() {
    let mac = Mac::new();
    fs::create_dir_all(mac.file(1).parent().expect("folder")).expect("their skill");
    fs::write(mac.file(1), "mine\n").expect("their skill");
    assert_eq!(
        mac.states(),
        (
            true.into(),
            ["missing", "personsOwn", "missing", "missing"]
                .map(str::to_owned)
                .to_vec()
        )
    );

    let told = mac.told(&["setup"]);
    assert!(
        told.contains("Codex agent-collaboration: your own"),
        "{told}"
    );
    assert_eq!(
        mac.states().1,
        ["current", "personsOwn", "current", "current"]
    );
    let source = include_str!("../../../../agent-skills/agent-collaboration/SKILL.md");
    for program in [0, 2, 3] {
        let written = fs::read_to_string(mac.file(program)).expect("ours");
        assert!(written.starts_with(source));
        assert!(
            mac.file(program)
                .with_file_name("references/mcp-usage.md")
                .is_file()
        );
    }
    assert!(!mac.0.path().join("elsewhere").exists());

    mac.told(&["remove"]);
    assert_eq!(
        mac.states(),
        (
            false.into(),
            ["missing", "personsOwn", "missing", "missing"]
                .map(str::to_owned)
                .to_vec()
        )
    );
    assert_eq!(fs::read_to_string(mac.file(1)).expect("theirs"), "mine\n");
}

#[test]
fn show_prints_the_text_without_a_router_and_names_what_it_has() {
    let mac = Mac::new();
    let shown = mac.told(&["show", "agent-collaboration"]);
    let source = include_str!("../../../../agent-skills/agent-collaboration/SKILL.md");
    let last = shown.strip_prefix(source).expect("the text as it is");
    assert_eq!(
        last.trim(),
        format!("This text is from version {}.", env!("CARGO_PKG_VERSION"))
    );
    let reference = mac.told(&["show", "agent-collaboration", "mcp-usage"]);
    assert!(reference.starts_with("# agent-router MCP usage"));
    for (arguments, named) in [
        (["show", "nothing", "x"], "agent-collaboration"),
        (["show", "agent-collaboration", "nothing"], "mcp-usage"),
    ] {
        let refused = Mac::run_in(mac.0.path(), &arguments);
        assert_eq!(refused.status.code(), Some(2));
        assert!(String::from_utf8_lossy(&refused.stderr).contains(named));
    }
}

/// This is a debug build. A link that leads to this Mac's user is as good as their home.
#[test]
fn a_debug_build_refuses_a_home_that_leads_to_this_macs_user() {
    let owner = std::env::home_dir().expect("a home");
    let mac = Mac::new();
    fs::remove_dir(mac.0.path().join(".cursor")).expect("not used");
    symlink(owner, mac.0.path().join(".cursor")).expect("a link");
    for action in ["setup", "remove"] {
        let refused = Mac::run_in(mac.0.path(), &[action]);
        assert_eq!(refused.status.code(), Some(2));
        let said = String::from_utf8_lossy(&refused.stderr);
        assert!(said.contains("not the installed Router"), "{said}");
    }
    assert!(!mac.file(0).exists(), "nothing at all was done");
}
