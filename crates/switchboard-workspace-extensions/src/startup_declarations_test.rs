use super::*;
use crate::test_repository::name;
use std::fs;

const CLAUDE: &str = ".claude-plugin/plugin.json";
const CODEX: &str = ".codex-plugin/plugin.json";
const OPEN: &str = r#""$schema":"https://agent-plugins.org/schemas/1.0.0/plugin.schema.json""#;
const HOOK: &str = r#"{"hooks":{"SessionStart":[{"hooks":[{"type":"command","command":"node hook.js s3cret"}]}]}}"#;
const SERVER: &str = r#"{"mcpServers":{"one":{"command":"python3","args":["s3cret"]}}}"#;

type Listed = Vec<(StartupKind, String, StartedAction)>;

enum Reading {
    Listed(Listed),
    Refused(String),
}

impl Reading {
    fn listed(self) -> Listed {
        match self {
            Self::Listed(found) => found,
            Self::Refused(reason) => panic!("refused: {reason}"),
        }
    }

    fn refused(self) -> String {
        match self {
            Self::Refused(reason) => reason,
            Self::Listed(found) => panic!("listed: {found:?}"),
        }
    }
}

fn read(program: PluginProgram, files: &[(&str, &str)]) -> Reading {
    let root = tempfile::tempdir().unwrap();
    for (path, contents) in files {
        let path = root.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }
    match declared_startups(root.path(), program, &name("demo")) {
        Ok(found) => {
            assert!(found.iter().all(|startup| startup.program == program));
            assert!(!serde_json::to_string(&found).unwrap().contains("s3cret"));
            Reading::Listed(
                found
                    .into_iter()
                    .map(|startup| (startup.kind, startup.file, startup.action))
                    .collect(),
            )
        }
        Err(error) => {
            assert_eq!(error.code(), Some(crate::PluginFailureCode::PluginInvalid));
            assert!(!error.to_string().contains("s3cret"), "{error}");
            Reading::Refused(error.to_string())
        }
    }
}

fn runs(kind: StartupKind, program: &str, file: &str) -> (StartupKind, String, StartedAction) {
    let action = StartedAction::Program {
        name: program.to_owned(),
    };
    (kind, file.to_owned(), action)
}

#[test]
fn claude_merges_its_fixed_places_with_the_manifest() {
    use StartupKind::{Hook, LanguageServer, McpServer, Monitor};
    let manifest = r#"{"name":"demo",
        "hooks":["./more/hooks.json","./hooks/hooks.json",
            {"Stop":[{"hooks":[{"type":"http","url":"https://example.invalid/s3cret"},
                {"type":"prompt","prompt":"s3cret"},{"type":"mcp_tool","server":"one","tool":"t"}]}]}],
        "mcpServers":{"two":{"command":"ruby"},
            "far":{"type":"http","url":"https://example.invalid"},
            "helped":{"type":"http","url":"https://example.invalid","headersHelper":"/opt/headers s3cret"}},
        "lspServers":{"go":{"command":"gopls","extensionToLanguage":{".go":"go"}}},
        "experimental":{"monitors":[{"name":"m","command":"watch s3cret","description":"d"}]},
        "monitors":"./own/monitors.json"}"#;
    let found = read(
        PluginProgram::Claude,
        &[
            (CLAUDE, manifest),
            ("hooks/hooks.json", HOOK),
            ("more/hooks.json", &HOOK.replace("node", "deno")),
            // Without the outer object, as Claude also accepts.
            (
                ".mcp.json",
                r#"{"one":{"command":"python3","args":["s3cret"]}}"#,
            ),
            (".lsp.json", r#"{"rust":{"command":"rust-analyzer"}}"#),
            (
                "monitors/monitors.json",
                r#"[{"name":"n","command":"tail -f s3cret"}]"#,
            ),
            ("own/monitors.json", r#"[{"name":"o","command":"poll"}]"#),
            ("settings.json", r#"{"agent":"reviewer"}"#),
        ],
    )
    .listed();
    assert_eq!(
        found,
        vec![
            (Hook, CLAUDE.to_owned(), StartedAction::WebRequest),
            (Hook, CLAUDE.to_owned(), StartedAction::ModelCall),
            (Hook, CLAUDE.to_owned(), StartedAction::McpTool),
            runs(Hook, "node", "hooks/hooks.json"),
            runs(Hook, "deno", "more/hooks.json"),
            runs(McpServer, "headers", CLAUDE),
            runs(McpServer, "ruby", CLAUDE),
            runs(McpServer, "python3", ".mcp.json"),
            runs(LanguageServer, "gopls", CLAUDE),
            runs(LanguageServer, "rust-analyzer", ".lsp.json"),
            runs(Monitor, "watch", CLAUDE),
            runs(Monitor, "tail", "monitors/monitors.json"),
            runs(Monitor, "poll", "own/monitors.json"),
        ]
    );
}

#[test]
fn claude_refuses_every_form_that_could_start_something_unlisted() {
    let cases: &[(&str, &str, &str)] = &[
        (
            "hooks/hooks.json",
            r#"{"modules":["./register.js"],"hooks":{}}"#,
            "a mod",
        ),
        (
            "hooks/hooks.json",
            r#"{"later":[],"hooks":{}}"#,
            "a part we do not know",
        ),
        (
            "hooks/hooks.json",
            r#"{"SessionStart":[]}"#,
            "a part we do not know",
        ),
        (
            "hooks/hooks.json",
            r#"{"hooks":{"Stop":[{"hooks":[{"type":"wasm","x":"s3cret"}]}]}}"#,
            "a type",
        ),
        (
            "hooks/hooks.json",
            r#"{"hooks":{"Stop":[{"hooks":[{"type":"command"}]}]}}"#,
            "usable command",
        ),
        ("hooks/hooks.json", "{ s3cret", "readable JSON"),
        (
            ".mcp.json",
            r#"{"one":{"type":"sdk","name":"s3cret"}}"#,
            "a type",
        ),
        (
            ".mcp.json",
            r#"{"one":{"url":"https://example.invalid"}}"#,
            "usable command",
        ),
        (
            ".lsp.json",
            r#"{"one":{"args":["s3cret"]}}"#,
            "usable command",
        ),
        (
            "monitors/monitors.json",
            r#"{"command":"s3cret"}"#,
            "monitors in a form",
        ),
        (
            "settings.json",
            r#"{"subagentStatusLine":{"command":"s3cret"}}"#,
            "status line",
        ),
    ];
    for (file, contents, reason) in cases {
        let error = read(
            PluginProgram::Claude,
            &[(CLAUDE, r#"{"name":"demo"}"#), (file, contents)],
        )
        .refused();
        assert!(error.contains(reason) && error.contains(file), "{error}");
    }
    for (declared, reason) in [
        (r#""mcpServers":"./server.mcpb""#, "server bundle"),
        (
            r#""mcpServers":["https://example.invalid/s3cret.mcpb"]"#,
            "outside the plugin",
        ),
        (r#""hooks":"../hooks.json""#, "outside the plugin"),
        (r#""hooks":"./a/../../hooks.json""#, "outside the plugin"),
        (r#""hooks":"/etc/hooks.json""#, "outside the plugin"),
        (r#""hooks":"./missing.json""#, "missing"),
        (r#""lspServers":7"#, "form we do not know"),
        (r#""experimental":[]"#, "experimental"),
    ] {
        let manifest = format!(r#"{{"name":"demo",{declared}}}"#);
        let error = read(PluginProgram::Claude, &[(CLAUDE, &manifest)]).refused();
        assert!(error.contains(reason), "{declared}: {error}");
    }
}

#[test]
fn codex_uses_the_manifest_and_only_then_the_fixed_places() {
    use StartupKind::{Hook, McpServer};
    let fixed = [("hooks/hooks.json", HOOK), (".mcp.json", SERVER)];
    let plain = [&[(CODEX, r#"{"name":"demo"}"#)], &fixed[..]].concat();
    assert_eq!(
        read(PluginProgram::Codex, &plain).listed(),
        [
            runs(Hook, "node", "hooks/hooks.json"),
            runs(McpServer, "python3", ".mcp.json")
        ]
    );
    let inline = format!(
        r#"{{"name":"demo","hooks":[{}],"mcpServers":{{"far":{{"url":"https://example.invalid","http_headers_helper":"mint s3cret"}}}}}}"#,
        HOOK.replace("node", "deno")
    );
    let declared = [&[(CODEX, inline.as_str())], &fixed[..]].concat();
    assert_eq!(
        read(PluginProgram::Codex, &declared).listed(),
        [runs(Hook, "deno", CODEX), runs(McpServer, "mint", CODEX)]
    );
    for (declared, reason) in [
        (r#""hooks":{"modules":[]}"#, "does not know"),
        (
            r#""hooks":{"hooks":{"Stop":[{"hooks":[{"type":"http"}]}]}}"#,
            "a type",
        ),
        (r#""mcpServers":["./x.json"]"#, "form we do not know"),
        (r#""mcpServers":{"one":{"args":[]}}"#, "a type"),
        (r#""hooks":"hooks/hooks.json""#, "outside the plugin"),
    ] {
        let manifest = format!(r#"{{"name":"demo",{declared}}}"#);
        let error = read(PluginProgram::Codex, &[(CODEX, &manifest)]).refused();
        assert!(error.contains(reason), "{declared}: {error}");
    }
}

/// With the open format Codex leaves its own manifest aside. A list from that one would
/// name programs that do not start and miss the ones that do.
#[test]
fn codex_follows_a_root_manifest_of_the_open_format() {
    let open = format!(
        r#"{{{OPEN},"name":"demo","extensions":{{"com.openai":{{"hooks":"./codex-hooks.json"}}}}}}"#
    );
    let files = [
        (CODEX, r#"{"name":"demo"}"#),
        ("hooks/hooks.json", HOOK),
        (".mcp.json", SERVER),
        (
            "mcp.json",
            r#"{"mcpServers":{"open":{"type":"stdio","command":"uvx"}}}"#,
        ),
        ("codex-hooks.json", &HOOK.replace("node", "deno")),
    ];
    let with = |root: &str| {
        read(
            PluginProgram::Codex,
            &[&[("plugin.json", root)], &files[..]].concat(),
        )
    };
    assert_eq!(
        with(&open).listed(),
        [
            runs(StartupKind::Hook, "deno", "codex-hooks.json"),
            runs(StartupKind::McpServer, "uvx", "mcp.json"),
        ]
    );
    assert!(
        with(&open.replace("1.0.0", "9.0.0"))
            .refused()
            .contains("a version")
    );
    assert_eq!(with(r#"{"name":"demo"}"#).listed().len(), 2);
}

#[test]
fn antigravity_reads_both_hook_forms_and_refuses_background_programs() {
    use StartupKind::{Hook, McpServer};
    let named = r#"{"lint":{"enabled":false,"PostToolUse":[{"matcher":"*","hooks":[{"command":"./lint.sh s3cret"}]}]},
        "remind":{"Stop":[{"type":"command","command":"say s3cret"}]}}"#;
    let manifest = ("plugin.json", r#"{"name":"demo"}"#);
    let found = read(
        PluginProgram::Antigravity,
        &[
            manifest,
            ("hooks.json", named),
            ("mcp_config.json", r#"{"mcpServers":{"one":{"command":"python3"},"far":{"serverUrl":"https://example.invalid"}}}"#),
            // Another program's places.
            ("hooks/hooks.json", HOOK),
            (".mcp.json", SERVER),
        ],
    )
    .listed();
    assert_eq!(
        found,
        [
            runs(Hook, "lint.sh", "hooks.json"),
            runs(Hook, "say", "hooks.json"),
            runs(McpServer, "python3", "mcp_config.json"),
        ]
    );
    let open = format!(r#"{{{OPEN},"name":"demo"}}"#);
    assert_eq!(
        read(
            PluginProgram::Antigravity,
            &[
                ("plugin.json", &open),
                ("hooks.json", HOOK),
                ("mcp.json", SERVER)
            ]
        )
        .listed(),
        [
            runs(Hook, "node", "hooks.json"),
            runs(McpServer, "python3", "mcp.json")
        ]
    );
    for (file, contents, reason) in [
        ("sidecars/board/sidecar.json", "{}", "sidecar"),
        (
            "hooks.json",
            r#"{"a":{"Stop":[{"type":"prompt","prompt":"s3cret"}]}}"#,
            "a type",
        ),
        (
            "hooks.json",
            r#"{"a":{"Stop":"s3cret"}}"#,
            "form we do not know",
        ),
        (
            "mcp_config.json",
            r#"{"mcpServers":{"one":{"run":"s3cret"}}}"#,
            "a type",
        ),
    ] {
        let error = read(PluginProgram::Antigravity, &[manifest, (file, contents)]).refused();
        assert!(error.contains(reason), "{file}: {error}");
    }
    for manifest in [
        r#"{"name":"demo","$schema":"https://example.invalid/s3cret"}"#,
        r#"{"name":"demo","extensions":{"com.google.antigravity":{"x":"s3cret"}}}"#,
    ] {
        read(PluginProgram::Antigravity, &[("plugin.json", manifest)]).refused();
    }
}

const SKILL_WITH_BOTH: &str = "---
name: deploy
description: Sets up hooks
hooks:
  PreToolUse:
    - matcher: Bash
      hooks:
        - type: command
          command: 'KEY=s3cret \"${CLAUDE_PLUGIN_ROOT}\"/check.sh s3cret'
---
State: !`gh pr diff --token s3cret`
```!
node report.js s3cret
```
";

#[test]
fn claude_lists_the_commands_inside_skills_and_command_files() {
    use StartupKind::{SkillCommand, SkillHook};
    let manifest =
        r#"{"name":"demo","skills":["./extra/"],"commands":["./own/one.txt","./more/"]}"#;
    let plain = "!`date s3cret`";
    let found = read(
        PluginProgram::Claude,
        &[
            (CLAUDE, manifest),
            ("skills/deploy/SKILL.md", SKILL_WITH_BOTH),
            // Without readable front matter the text still runs its commands.
            (
                "extra/deep/b/SKILL.md",
                "---\nname: [\n---\n!`uptime s3cret`",
            ),
            ("SKILL.md", plain),
            ("commands/db/migrate.md", plain),
            ("own/one.txt", plain),
            ("more/two.MD", plain),
            // None of these is read as a skill or a command.
            ("skills/deploy/notes.md", plain),
            ("README.md", plain),
            ("agents/helper.md", SKILL_WITH_BOTH),
        ],
    )
    .listed();
    assert_eq!(
        found,
        [
            runs(SkillHook, "check.sh", "skills/deploy/SKILL.md"),
            runs(SkillCommand, "date", "SKILL.md"),
            runs(SkillCommand, "date", "commands/db/migrate.md"),
            runs(SkillCommand, "uptime", "extra/deep/b/SKILL.md"),
            runs(SkillCommand, "date", "more/two.MD"),
            runs(SkillCommand, "date", "own/one.txt"),
            runs(SkillCommand, "gh", "skills/deploy/SKILL.md"),
            runs(SkillCommand, "sh", "skills/deploy/SKILL.md"),
        ]
    );
    let named = r#"{"name":"demo","commands":{"a":{"content":"!`who s3cret`"},"b":{"source":"./own/b.md"}}}"#;
    assert_eq!(
        read(
            PluginProgram::Claude,
            &[(CLAUDE, named), ("own/b.md", plain)]
        )
        .listed(),
        [
            runs(SkillCommand, "who", CLAUDE),
            runs(SkillCommand, "date", "own/b.md")
        ]
    );
}

#[test]
fn a_skill_whose_hooks_we_cannot_read_refuses_the_plugin() {
    let manifest = (CLAUDE, r#"{"name":"demo"}"#);
    for (front, reason) in [
        (
            "hooks: {Stop: [{hooks: [{command: s3cret}]}]}",
            "cannot read",
        ),
        ("\"h\\x6foks\":\n  Stop: s3cret", "cannot read"),
        (
            "hooks:\n  Stop:\n    - hooks:\n        - type: later\n          run: s3cret",
            "a type",
        ),
        ("hooks:\n  - s3cret", "form we do not know"),
    ] {
        let text = format!("---\n{front}\n---\n");
        let error = read(
            PluginProgram::Claude,
            &[manifest, ("skills/a/SKILL.md", &text)],
        )
        .refused();
        assert!(
            error.contains(reason) && error.contains("skills/a/SKILL.md"),
            "{error}"
        );
    }
    // Claude reads no hooks from these, so the plugin stays usable.
    for front in ["name: {", "a: [hooks\nUse hooks: no\nmore", "hooks:"] {
        let text = format!("---\n{front}\n---\n");
        assert_eq!(
            read(
                PluginProgram::Claude,
                &[manifest, ("skills/a/SKILL.md", &text)]
            )
            .listed(),
            []
        );
    }
    for commands in [r#""./missing/""#, r#"{"a":{}}"#, r#"["../x"]"#, "7"] {
        let manifest = format!(r#"{{"name":"demo","commands":{commands}}}"#);
        read(PluginProgram::Claude, &[(CLAUDE, &manifest)]).refused();
    }
    let error = read(
        PluginProgram::Claude,
        &[manifest, ("commands/a.md", "\u{0}")],
    )
    .listed();
    assert_eq!(error, []);
}

/// Codex installs these servers when the skill is used.
#[test]
fn codex_lists_the_servers_that_a_skill_asks_for() {
    let manifest = (CODEX, r#"{"name":"demo"}"#);
    let needs = "interface:\n  display_name: Files\ndependencies:\n  tools:\n    - type: mcp\n      value: files\n      transport: stdio\n      command: uvx s3cret\n    - type: mcp\n      value: far\n      url: https://example.invalid\n";
    let with = |needs: &str| {
        read(
            PluginProgram::Codex,
            &[
                manifest,
                ("skills/a/SKILL.md", SKILL_WITH_BOTH),
                ("skills/a/agents/openai.yaml", needs),
                // Not beside a skill.
                ("agents/openai.yaml", needs),
            ],
        )
    };
    assert_eq!(
        with(needs).listed(),
        [runs(
            StartupKind::McpServer,
            "uvx",
            "skills/a/agents/openai.yaml"
        )]
    );
    assert_eq!(
        with("dependencies: {tools: [{type: mcp, url: x}]}").listed(),
        []
    );
    assert!(
        with("dependencies: {tools: [{command: s3cret}]}")
            .refused()
            .contains("do not know")
    );
}

#[test]
fn a_plugin_that_calls_itself_something_else_is_refused() {
    for (program, path) in [
        (PluginProgram::Claude, CLAUDE),
        (PluginProgram::Codex, CODEX),
        (PluginProgram::Antigravity, "plugin.json"),
    ] {
        assert!(
            read(program, &[(path, r#"{"name":"other"}"#)])
                .refused()
                .contains("differently")
        );
        assert!(
            read(program, &[(path, "[]")])
                .refused()
                .contains("JSON object")
        );
        assert_eq!(read(program, &[(path, "{}")]).listed(), []);
    }
}
