use super::*;
use crate::{
    program_ports::{CodexDecision, CodexRuleCheck},
    setup_report::{EntryState, ProgramReport, check_codex_rules, report},
    stop_point::step,
};
use futures_util::future::BoxFuture;
use hegel::{Hegel, Settings, TestCase, generators as gs};
use reach_test_support::ReachTracker;
use serde_json::json;
use std::{
    cell::RefCell,
    collections::BTreeMap,
    fs,
    path::Path,
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

/// Claude's own command: it changes `~/.claude.json` and rewrites it in its own form.
#[derive(Default)]
struct StandInClaude {
    file: PathBuf,
    /// The calls to refuse, by their number.
    refuse: Vec<usize>,
    calls: AtomicUsize,
    log: Mutex<Vec<String>>,
}

impl StandInClaude {
    fn change(&self, said: String, change: impl FnOnce(&mut Map<String, Value>) -> bool) -> bool {
        self.log.lock().unwrap().push(said);
        if step().is_err() {
            return false;
        }
        if self
            .refuse
            .contains(&self.calls.fetch_add(1, Ordering::SeqCst))
        {
            return false;
        }
        let text = fs::read_to_string(&self.file).unwrap_or_else(|_| "{}".to_owned());
        let mut settings: Value = serde_json::from_str(&text).unwrap();
        let settings_map = settings.as_object_mut().unwrap();
        let servers = settings_map
            .entry("mcpServers")
            .or_insert_with(|| json!({}));
        if !change(servers.as_object_mut().unwrap()) {
            return false;
        }
        fs::write(&self.file, serde_json::to_string_pretty(&settings).unwrap()).unwrap();
        // Claude can be stopped after it did its work.
        step().is_ok()
    }

    fn answer(done: bool) -> BoxFuture<'static, Result<(), String>> {
        let answer = done
            .then_some(())
            .ok_or_else(|| "it ended with code 1".to_owned());
        Box::pin(std::future::ready(answer))
    }
}

impl ClaudeServers for StandInClaude {
    fn add<'a>(&'a self, name: &'a str, server: &'a Value) -> BoxFuture<'a, Result<(), String>> {
        Self::answer(self.change(format!("add {name}"), |servers| {
            let is_free = !servers.contains_key(name);
            if is_free {
                servers.insert(name.to_owned(), server.clone());
            }
            is_free
        }))
    }
    fn remove<'a>(&'a self, name: &'a str) -> BoxFuture<'a, Result<(), String>> {
        Self::answer(self.change(format!("remove {name}"), |servers| {
            servers.remove(name).is_some()
        }))
    }
}

pub(super) struct Home {
    folder: tempfile::TempDir,
    claude: Arc<StandInClaude>,
}

pub(super) const FILES: [&str; 6] = [
    ".claude.json",
    ".claude/settings.json",
    ".codex/config.toml",
    ".codex/rules/switchboard.rules",
    ".gemini/config/mcp_config.json",
    ".gemini/antigravity-cli/settings.json",
];

pub(super) fn router(port: u16) -> RouterEndpoints {
    RouterEndpoints::at(([127, 0, 0, 1], port).into(), |tools| match tools {
        RouterTools::Session => "/mcp/session",
        RouterTools::Coordination => "/mcp/coordination",
        RouterTools::Workspace => "/mcp/workspace",
    })
}

impl Home {
    /// A home in which all three programs were used, with `files`.
    pub(super) fn with(files: &[(&str, &str)]) -> Self {
        Self::refusing(files, Vec::new())
    }

    fn refusing(files: &[(&str, &str)], refuse: Vec<usize>) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let home = folder.path().join("home");
        for used in [".claude", ".codex", ".gemini/antigravity-cli"] {
            fs::create_dir_all(home.join(used)).unwrap();
        }
        fs::create_dir(folder.path().join("router")).unwrap();
        let claude = Arc::new(StandInClaude {
            file: home.join(".claude.json"),
            refuse,
            ..StandInClaude::default()
        });
        let home = Self { folder, claude };
        for (name, text) in files {
            home.write(name, text);
        }
        home
    }

    pub(super) fn path(&self, name: &str) -> PathBuf {
        self.folder.path().join("home").join(name)
    }

    pub(super) fn write(&self, name: &str, text: &str) {
        let path = self.path(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    pub(super) fn text(&self, name: &str) -> Option<String> {
        fs::read_to_string(self.path(name)).ok()
    }

    fn files(&self) -> BTreeMap<&'static str, Option<String>> {
        FILES
            .into_iter()
            .map(|name| (name, self.text(name)))
            .collect()
    }

    pub(super) fn setup(&self) -> HarnessSetup {
        HarnessSetup {
            root: self.folder.path().join("router"),
            settings: PersonalSettings::in_home(self.folder.path().join("home")),
            claude: self.claude.clone(),
        }
    }

    pub(super) async fn apply(&self, port: u16) -> Vec<SetupProblem> {
        let outcome = self
            .setup()
            .apply(&router(port), SetupReason::RouterStarts)
            .await;
        match outcome.unwrap() {
            SetupOutcome::Done(problems) => problems,
            SetupOutcome::TurnedOff => panic!("it is on"),
        }
    }

    fn report(&self, program: HarnessProgram, port: u16) -> ProgramReport {
        report(&self.setup().settings, program, Some(&router(port)))
    }
}

pub(super) fn block_on<T>(work: impl Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(work)
}

fn all_present(home: &Home, port: u16) {
    for program in HarnessProgram::ALL {
        let report = home.report(program, port);
        assert_eq!(report.problems, Vec::<String>::new());
        for entry in report.servers.iter().chain(&report.rules) {
            assert_eq!(
                entry.state,
                EntryState::Present,
                "{program:?} {}",
                entry.name
            );
        }
        assert_eq!(report.servers.len(), 3);
    }
}

#[tokio::test]
async fn an_empty_home_gets_everything_and_nothing_is_left_after_undo() {
    let home = Home::with(&[]);
    assert_eq!(home.apply(28_000).await, []);
    all_present(&home, 28_000);
    assert_eq!(home.text(FILES[3]), Some(codex_rules()));
    let once = home.files();
    assert_eq!(home.apply(28_000).await, []);
    assert_eq!(home.files(), once, "twice is once");
    assert_eq!(
        home.claude.log.lock().unwrap().len(),
        3,
        "Claude is asked once for each"
    );

    assert_eq!(home.setup().undo().await.unwrap(), []);
    let mut after = home.files();
    // Claude keeps its own file, as it writes it.
    let claude = after.insert(FILES[0], None).unwrap().unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&claude).unwrap(),
        json!({"mcpServers": {}})
    );
    assert_eq!(after, Home::with(&[]).files());
    let started = home
        .setup()
        .apply(&router(28_000), SetupReason::RouterStarts)
        .await;
    assert_eq!(started.unwrap(), SetupOutcome::TurnedOff);
    assert_eq!(home.text(FILES[2]), None, "off stays off");
    let asked = home
        .setup()
        .apply(&router(28_000), SetupReason::PersonAsks)
        .await;
    assert_eq!(asked.unwrap(), SetupOutcome::Done(Vec::new()));
    all_present(&home, 28_000);
}

#[tokio::test]
async fn a_program_that_was_never_used_here_gets_nothing() {
    let home = Home::with(&[]);
    fs::remove_dir(home.path(".codex")).unwrap();
    fs::remove_dir_all(home.path(".gemini")).unwrap();
    assert_eq!(home.apply(28_000).await, []);
    assert!(!home.path(".codex").exists() && !home.path(".gemini").exists());
    assert!(!home.report(HarnessProgram::Codex, 28_000).used);
}

const EARLIER: [(&str, &str); 3] = [
    (
        ".claude.json",
        r#"{"mcpServers": {"agent-router-session": {"headers": {"X": "1"}, "type": "http", "url": "http://127.0.0.1:19742/mcp/session"}}}"#,
    ),
    (
        ".codex/config.toml",
        "[mcp_servers.agent-router-session] # mine\nurl = \"http://127.0.0.1:19742/mcp/session\" # old\nenabled_tools = [\"x\"]\n",
    ),
    (
        ".gemini/config/mcp_config.json",
        r#"{"mcpServers": {"agent-router-session": {"serverUrl": "http://localhost:19742/mcp"}}}"#,
    ),
];

/// The Router came up on another port. Ours and the person's older entries follow it, and
/// undo gives the person's entry the address back that it had.
#[tokio::test]
async fn an_earlier_address_of_this_macs_router_is_corrected_and_given_back() {
    let home = Home::with(&EARLIER);
    let before = home.files();
    assert_eq!(home.apply(28_000).await, []);
    assert_eq!(home.apply(28_001).await, []);
    all_present(&home, 28_001);
    let claude: Value = serde_json::from_str(&home.text(FILES[0]).unwrap()).unwrap();
    assert_eq!(
        claude["mcpServers"]["agent-router-session"]["headers"],
        json!({"X": "1"})
    );
    assert!(home.text(FILES[2]).unwrap().starts_with(
        "[mcp_servers.agent-router-session] # mine\nurl = \"http://127.0.0.1:28001/mcp/session\" # old\n"
    ));
    assert_eq!(home.setup().undo().await.unwrap(), []);
    let after = home.files();
    for name in &FILES[1..] {
        assert_eq!(after[name], before[name], "{name}");
    }
    let claude: Value = serde_json::from_str(&home.text(FILES[0]).unwrap()).unwrap();
    assert_eq!(claude, serde_json::from_str::<Value>(EARLIER[0].1).unwrap());
}

/// Claude refuses the new address: the server with the old one goes back, and it is said.
#[tokio::test]
async fn a_refused_correction_in_claude_puts_the_old_server_back() {
    let home = Home::refusing(&EARLIER[..1], vec![1]);
    let problems = home.apply(28_000).await;
    assert_eq!(problems.len(), 1);
    assert_eq!(problems[0].place, "~/.claude.json");
    assert!(
        problems[0]
            .reason
            .contains("add-json: it ended with code 1"),
        "{}",
        problems[0]
    );
    let claude: Value = serde_json::from_str(&home.text(FILES[0]).unwrap()).unwrap();
    assert_eq!(claude, serde_json::from_str::<Value>(EARLIER[0].1).unwrap());
    assert_eq!(home.apply(28_000).await, [], "the next start does it");
    all_present(&home, 28_000);

    let home = Home::refusing(&EARLIER[..1], vec![1, 2]);
    let problems = home.apply(28_000).await;
    assert!(
        problems[0].reason.contains("could not be put back"),
        "{}",
        problems[0]
    );
    assert_eq!(home.apply(28_000).await, [], "the next start does it");
    all_present(&home, 28_000);
    let claude: Value = serde_json::from_str(&home.text(FILES[0]).unwrap()).unwrap();
    assert_eq!(
        claude["mcpServers"]["agent-router-session"],
        json!({"headers": {"X": "1"}, "type": "http", "url": "http://127.0.0.1:28000/mcp/session"})
    );
    assert_eq!(home.setup().undo().await.unwrap(), []);
    let claude: Value = serde_json::from_str(&home.text(FILES[0]).unwrap()).unwrap();
    assert_eq!(claude, serde_json::from_str::<Value>(EARLIER[0].1).unwrap());
}

/// A rule for our name would hold for the person's server, so neither is written.
#[tokio::test]
async fn a_server_of_the_persons_own_under_our_name_keeps_our_set_out() {
    let files = [
        (
            FILES[0],
            r#"{"mcpServers": {"agent-router-session": {"command": "mine"}}}"#,
        ),
        (
            FILES[2],
            "[mcp_servers.agent-router-workspace]\ncommand = \"mine\"\n",
        ),
        (
            FILES[4],
            r#"{"mcpServers": {"agent-router-session": {"serverUrl": "https://example.com/mcp"}}}"#,
        ),
    ];
    let home = Home::with(&files);
    assert_eq!(home.apply(28_000).await, []);
    for (name, text) in files {
        assert_eq!(home.text(name).as_deref(), Some(text), "{name}");
    }
    for name in [FILES[1], FILES[5]] {
        let rules = home.text(name).unwrap();
        assert!(!rules.contains("agent-router-"), "{rules}");
        assert!(rules.contains("agent-collaboration"));
    }
    assert!(
        home.text(FILES[1])
            .unwrap()
            .contains("mcp__router-session__*")
    );
    let states: Vec<_> = home.report(HarnessProgram::Codex, 28_000).servers;
    assert_eq!(states[2].state, EntryState::Persons);

    // The person puts one of theirs there later: ours goes.
    let home = Home::with(&[]);
    assert_eq!(home.apply(28_000).await, []);
    home.write(FILES[4], files[2].1);
    assert_eq!(home.apply(28_000).await, []);
    assert_eq!(home.text(FILES[4]).as_deref(), Some(files[2].1));
    assert!(!home.text(FILES[5]).unwrap().contains("mcp("));
}

#[tokio::test]
async fn a_file_that_cannot_be_used_is_left_and_named_and_the_others_are_done() {
    let files = [
        (FILES[1], "{ \"permissions\": [] }"),
        (FILES[2], "mcp_servers = 3\n"),
        (FILES[3], "# the person's own\n"),
        (FILES[4], "{ not json"),
    ];
    let home = Home::with(&files);
    let problems = home.apply(28_000).await;
    let places: Vec<_> = problems
        .iter()
        .map(|problem| problem.place.as_str())
        .collect();
    assert_eq!(
        places,
        [
            "~/.claude/settings.json",
            "~/.codex/config.toml",
            "~/.codex/rules/switchboard.rules",
            "~/.gemini/config/mcp_config.json"
        ]
    );
    for (name, text) in files {
        assert_eq!(home.text(name).as_deref(), Some(text), "{name}");
    }
    assert!(
        home.text(FILES[0])
            .unwrap()
            .contains("agent-router-session")
    );
    let rules = home.text(FILES[5]).unwrap();
    assert!(
        rules.contains("command(") && !rules.contains("mcp("),
        "no rule without its server"
    );
    let report = home.report(HarnessProgram::Antigravity, 28_000);
    assert_eq!(report.problems.len(), 1);
    assert!(
        !report.problems[0].contains("not json"),
        "nothing of the file is shown"
    );
}

/// chezmoi writes its own file over ours. The next start puts ours back, and what undo takes
/// out is still only ours.
#[tokio::test]
async fn entries_that_another_program_took_out_come_back_at_the_next_start() {
    let own = "{\n  \"permissions\": {\n    \"allow\": [\n      \"Bash(agent-sessions:*)\"\n    ]\n  }\n}\n";
    let home = Home::with(&[(FILES[1], own)]);
    assert_eq!(home.apply(28_000).await, []);
    home.write(FILES[1], own);
    assert_eq!(home.apply(28_000).await, []);
    all_present(&home, 28_000);
    assert_eq!(home.setup().undo().await.unwrap(), []);
    assert_eq!(
        home.text(FILES[1]).as_deref(),
        Some(own),
        "the person had that rule"
    );
}

struct CodexOf(fn(&Path, &[&str]) -> Result<CodexDecision, String>);

impl CodexRuleCheck for CodexOf {
    fn decide<'a>(
        &'a self,
        rules: &'a [PathBuf],
        command: &'a [&'a str],
    ) -> BoxFuture<'a, Result<CodexDecision, String>> {
        let answers = rules.iter().map(|file| (self.0)(file, command));
        let answer = answers
            .into_iter()
            .try_fold(CodexDecision::Allowed, |all, one| {
                let one = one?;
                Ok(if all == CodexDecision::HeldBack {
                    all
                } else {
                    one
                })
            });
        Box::pin(std::future::ready(answer))
    }
}

#[tokio::test]
async fn the_report_names_what_holds_our_entries_back() {
    let home = Home::with(&[
        (
            FILES[1],
            r#"{"permissions": {"deny": ["Bash(codex-router doctor:*)", "mcp__agent-router-session"], "ask": ["Bash(secret-tool:*)"], "allow": ["mcp__agent-router__x"]}}"#,
        ),
        (".codex/rules/default.rules", "mine"),
    ]);
    assert_eq!(home.apply(28_000).await, []);
    let claude = home.report(HarnessProgram::Claude, 28_000);
    let held: Vec<_> = claude
        .rules
        .iter()
        .filter(|entry| entry.state == EntryState::HeldBack)
        .map(|entry| entry.name.as_str())
        .collect();
    assert_eq!(
        held,
        [
            "mcp__agent-router-session__*",
            "Bash(codex-router doctor:*)"
        ]
    );
    assert!(claude.is_complete());
    assert_eq!(claude.rules_without_server, ["mcp__agent-router__x"]);
    assert!(
        !serde_json::to_string(&claude)
            .unwrap()
            .contains("secret-tool")
    );

    let settings = home.setup().settings;
    let mut codex = home.report(HarnessProgram::Codex, 28_000);
    let held = CodexOf(|file, command| {
        let is_held = file.ends_with("default.rules") && command.contains(&"host");
        Ok(if is_held {
            CodexDecision::HeldBack
        } else {
            CodexDecision::Allowed
        })
    });
    check_codex_rules(&settings, &held, &mut codex).await;
    let states: Vec<_> = codex
        .rules
        .iter()
        .filter(|entry| entry.state == EntryState::HeldBack)
        .map(|entry| entry.name.as_str())
        .collect();
    assert_eq!(states, ["codex-router host status"]);

    let mut codex = home.report(HarnessProgram::Codex, 28_000);
    let broken = CodexOf(|file, _| {
        if file.ends_with("default.rules") {
            Err("code 1".to_owned())
        } else {
            Ok(CodexDecision::Allowed)
        }
    });
    check_codex_rules(&settings, &broken, &mut codex).await;
    assert_eq!(
        codex.problems,
        [
            "~/.codex/rules/default.rules: Codex cannot read it, and then applies none of the rule files"
        ]
    );
    assert!(codex.rules.is_empty() && !codex.is_complete());
}

fn json_text(case: &TestCase, reach: &mut ReachTracker, key: &str) -> Option<String> {
    let rules = [
        "{\"permissions\": {\"allow\": [\"Read\", \"Bash(agent-sessions:*)\"], \"deny\": [\"command(agent-collaboration)\"]}}",
        "{\n\t\"permissions\": {\n\t\t\"allow\": [], // none\n\t},\n}\n",
        "{\"permissions\":{},\"z\":[1,{\"a\":null}]}",
        "{}",
        "{ /* nothing */ }\n",
        "",
        " \n",
    ];
    let servers = [
        "{\"mcpServers\": {\"notes\": {\"command\": \"n\"}, \"agent-router-workspace\": {\"serverUrl\": \"http://127.0.0.1:28000/mcp/workspace\"}}}",
        "{\n  // mine\n  \"mcpServers\": {\n    \"agent-router-session\": {\n      \"serverUrl\": \"http://127.0.0.1:5/mcp/session\" // old\n    }\n  }\n}",
        "{\"mcpServers\":{ }}",
        "{\"other\":1}",
        "",
    ];
    let texts: &[&str] = if key == "rules" { &rules } else { &servers };
    let pick = case.draw(gs::integers::<usize>().max_value(texts.len()));
    let text = texts.get(pick)?;
    if text.trim().is_empty() {
        reach.mark("an empty file");
    }
    if text.contains("//") {
        reach.mark("a comment");
    }
    Some((*text).to_owned())
}

/// Whatever the person has: twice is once, every byte that is not ours stays, a deny stays,
/// and undo gives each file back as it was, also after more starts on other ports.
#[test]
fn undo_gives_every_file_back_whatever_was_in_it() {
    let reach = RefCell::new(ReachTracker::new(&[
        "an empty file",
        "a comment",
        "a missing file",
        "another port",
        "the person wrote meanwhile",
    ]));
    Hegel::new(|case| {
        let mut marks = reach.borrow_mut();
        let codex = [
            "",
            "a = 1",
            "[mcp_servers.notes]\ncommand = \"n\"\n",
            "[mcp_servers.agent-router-session]\nurl = 'http://127.0.0.1:9/mcp/session'\n",
            "# only this\n",
        ];
        let pick = case.draw(gs::integers::<usize>().max_value(codex.len()));
        let files: Vec<(&str, String)> = [
            (FILES[1], json_text(&case, &mut marks, "rules")),
            (FILES[2], codex.get(pick).map(|&text| text.to_owned())),
            (FILES[4], json_text(&case, &mut marks, "servers")),
            (FILES[5], json_text(&case, &mut marks, "rules")),
        ]
        .into_iter()
        .filter_map(|(name, text)| Some((name, text?)))
        .collect();
        if files.len() < 4 {
            marks.mark("a missing file");
        }
        let borrowed: Vec<_> = files
            .iter()
            .map(|(name, text)| (*name, text.as_str()))
            .collect();
        let home = Home::with(&borrowed);
        let mut before = home.files();
        assert_eq!(block_on(home.apply(28_000)), []);
        let once = home.files();
        assert_eq!(block_on(home.apply(28_000)), []);
        assert_eq!(home.files(), once, "twice is once");
        for name in [FILES[1], FILES[5]] {
            let denies = |text: &Option<String>| {
                text.as_deref().is_some_and(|text| {
                    text.contains("\"deny\": [\"command(agent-collaboration)\"]")
                })
            };
            assert_eq!(denies(&once[name]), denies(&before[name]));
        }
        if case.draw(gs::booleans()) {
            marks.mark("another port");
            assert_eq!(block_on(home.apply(28_001)), []);
        }
        if case.draw(gs::booleans()) {
            // Codex adds a table of its own at the end.
            marks.mark("the person wrote meanwhile");
            let more = "\n[projects.\"/x\"]\ntrust_level = \"trusted\"\n";
            home.write(FILES[2], &format!("{}{more}", home.text(FILES[2]).unwrap()));
            let had = before[FILES[2]].clone().unwrap_or_default();
            before.insert(FILES[2], Some(format!("{had}{more}")));
        }
        assert_eq!(block_on(home.setup().undo()).unwrap(), []);
        let mut after = home.files();
        after.insert(FILES[0], None);
        assert_eq!(after, before);
        drop(marks);
    })
    .settings(Settings::new().test_cases(60))
    .run();
    reach.into_inner().assert_all_reached();
}
