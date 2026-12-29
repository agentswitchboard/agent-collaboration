//! What stands in the person's settings of ours. Reading it changes nothing, and it names
//! nothing of theirs but what is in our way.

use crate::{
    codex_settings, json_text,
    owner_file::{self, FileProblem},
    personal_settings::{HarnessProgram, PersonalSettings},
    program_ports::{CodexDecision, CodexRuleCheck},
    server_kind::kind_of,
};
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeSet;
use switchboard_harness_baseline::{
    ALLOWED_COMMANDS, PlainServer, RouterEndpoints, RouterTools, antigravity_chat_rules,
    antigravity_rule_is_restricted, claude_rule_is_restricted, claude_rules, json_server_url,
    settings_rules,
};

/// How one entry of ours stands in the settings.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum EntryState {
    Present,
    Missing,
    /// It leads to this Mac's Router at an earlier port or path.
    EarlierAddress,
    /// The person has switched it off, denies it, or wants to be asked.
    HeldBack,
    /// The person has a server of their own under our name.
    Persons,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct Entry {
    pub name: String,
    pub state: EntryState,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgramReport {
    pub program: HarnessProgram,
    /// The program has a folder in this home.
    pub used: bool,
    pub servers: Vec<Entry>,
    pub rules: Vec<Entry>,
    /// Rules of the person for a Router server that is not there any more. They do nothing.
    pub rules_without_server: Vec<String>,
    /// Each file that could not be read or used, and why.
    pub problems: Vec<String>,
}

impl ProgramReport {
    const fn unused(program: HarnessProgram) -> Self {
        Self {
            program,
            used: false,
            servers: Vec::new(),
            rules: Vec::new(),
            rules_without_server: Vec::new(),
            problems: Vec::new(),
        }
    }

    /// Nothing is missing and nothing is in the way.
    #[must_use]
    pub fn is_complete(&self) -> bool {
        self.problems.is_empty()
            && self
                .servers
                .iter()
                .chain(&self.rules)
                .all(|entry| matches!(entry.state, EntryState::Present | EntryState::HeldBack))
    }
}

fn server_entries(
    router: Option<&RouterEndpoints>,
    find: impl Fn(&str) -> Option<(Option<String>, bool)>,
) -> Vec<Entry> {
    RouterTools::ALL
        .into_iter()
        .map(|tools| {
            let name = tools.plain_server();
            let state = match find(name) {
                None => EntryState::Missing,
                Some((url, off)) => match kind_of(router, name, url.as_deref()) {
                    PlainServer::Persons => EntryState::Persons,
                    PlainServer::Earlier => EntryState::EarlierAddress,
                    PlainServer::Current if off => EntryState::HeldBack,
                    PlainServer::Current => EntryState::Present,
                },
            };
            Entry {
                name: name.to_owned(),
                state,
            }
        })
        .collect()
}

fn rule_entries(
    settings: &Value,
    rules: impl Iterator<Item = String>,
    is_restricted: impl Fn(&Value, &str) -> bool,
) -> Vec<Entry> {
    let allowed: BTreeSet<&str> = settings_rules(settings, "allow").collect();
    rules
        .map(|rule| {
            let state = if is_restricted(settings, &rule) {
                EntryState::HeldBack
            } else if allowed.contains(rule.as_str()) {
                EntryState::Present
            } else {
                EntryState::Missing
            };
            Entry { name: rule, state }
        })
        .collect()
}

/// The names of Router servers that `rules` allow and that `servers` does not have. A session
/// brings its own, so those are never missing.
fn rules_without_server(
    settings: &Value,
    server_of: impl Fn(&str) -> Option<&str>,
    has: impl Fn(&str) -> bool,
) -> Vec<String> {
    settings_rules(settings, "allow")
        .filter(|rule| {
            server_of(rule).is_some_and(|server| {
                server.starts_with("agent-router")
                    && server != switchboard_harness_baseline::CONNECTORS_SERVER
                    && !has(server)
            })
        })
        .map(str::to_owned)
        .collect()
}

fn read_json(
    settings: &PersonalSettings,
    program: HarnessProgram,
    is_rules: bool,
    problems: &mut Vec<String>,
) -> Value {
    let file = if is_rules {
        program.rules_file()
    } else {
        program.servers_file()
    };
    let path = settings.path(file);
    let empty = || Value::Object(serde_json::Map::new());
    let read = owner_file::read(&path).and_then(|text| match text {
        Some(text) if !text.trim().is_empty() => {
            json_text::read(&text).map_err(|_| FileProblem::UnknownForm)
        }
        Some(_) | None => Ok(empty()),
    });
    read.unwrap_or_else(|problem| {
        problems.push(format!("{}: {problem}", settings.shown(&path)));
        empty()
    })
}

/// Reads what is there for `program`. For Codex's rules see [`check_codex_rules`].
#[must_use]
pub fn report(
    settings: &PersonalSettings,
    program: HarnessProgram,
    router: Option<&RouterEndpoints>,
) -> ProgramReport {
    if !settings.uses(program) {
        return ProgramReport::unused(program);
    }
    let mut problems = Vec::new();
    if program == HarnessProgram::Codex {
        let path = settings.path(program.servers_file());
        let servers = owner_file::read(&path)
            .and_then(|text| Ok(codex_settings::servers(&text.unwrap_or_default())?))
            .unwrap_or_else(|problem| {
                problems.push(format!("{}: {problem}", settings.shown(&path)));
                toml::Table::new()
            });
        let servers = server_entries(router, |name| {
            let entry = servers.get(name)?;
            let off = entry.get("enabled").and_then(toml::Value::as_bool) == Some(false);
            Some((codex_settings::server_url(entry).map(str::to_owned), off))
        });
        return ProgramReport {
            program,
            used: true,
            servers,
            rules: Vec::new(),
            rules_without_server: Vec::new(),
            problems,
        };
    }
    let found = read_json(settings, program, false, &mut problems);
    let servers = found.get("mcpServers");
    let has = |name: &str| servers.is_some_and(|servers| servers.get(name).is_some());
    let entries = server_entries(router, |name| {
        let entry = servers?.get(name)?;
        let off = entry.get("disabled").and_then(Value::as_bool) == Some(true);
        Some((json_server_url(entry).map(str::to_owned), off))
    });
    let rules = read_json(settings, program, true, &mut problems);
    let (rule_entries, rules_without_server) = if program == HarnessProgram::Claude {
        (
            rule_entries(&rules, claude_rules(), claude_rule_is_restricted),
            rules_without_server(
                &rules,
                |rule| rule.strip_prefix("mcp__")?.split("__").next(),
                has,
            ),
        )
    } else {
        (
            rule_entries(
                &rules,
                antigravity_chat_rules(),
                antigravity_rule_is_restricted,
            ),
            rules_without_server(
                &rules,
                |rule| rule.strip_prefix("mcp(")?.split(['/', ')']).next(),
                has,
            ),
        )
    };
    ProgramReport {
        program,
        used: true,
        servers: entries,
        rules: rule_entries,
        rules_without_server,
        problems,
    }
}

/// Adds to Codex's report what Codex itself makes of the rule files.
pub async fn check_codex_rules(
    settings: &PersonalSettings,
    check: &dyn CodexRuleCheck,
    report: &mut ProgramReport,
) {
    if !report.used {
        return;
    }
    let files = settings.codex_rule_files();
    let command_name = |words: &[&str]| words.join(" ");
    if files.is_empty() {
        report.rules = ALLOWED_COMMANDS
            .into_iter()
            .map(|words| Entry {
                name: command_name(words),
                state: EntryState::Missing,
            })
            .collect();
        return;
    }
    let has_ours = files.contains(&settings.path(HarnessProgram::Codex.rules_file()));
    for words in ALLOWED_COMMANDS {
        let state = match check.decide(&files, words).await {
            Ok(CodexDecision::Allowed) => EntryState::Present,
            Ok(CodexDecision::HeldBack) if has_ours => EntryState::HeldBack,
            Ok(CodexDecision::HeldBack) => EntryState::Missing,
            Err(reason) => {
                // Name the file that is at fault, when it is one alone.
                let mut at_fault = Vec::new();
                for file in &files {
                    if check
                        .decide(std::slice::from_ref(file), words)
                        .await
                        .is_err()
                    {
                        at_fault.push(settings.shown(file));
                    }
                }
                report
                    .problems
                    .push(if at_fault.is_empty() || at_fault.len() == files.len() {
                        format!("Codex did not check its rule files: {reason}")
                    } else {
                        format!(
                            "{}: Codex cannot read it, and then applies none of the rule files",
                            at_fault.join(", ")
                        )
                    });
                return;
            }
        };
        report.rules.push(Entry {
            name: command_name(words),
            state,
        });
    }
}

/// Our entries as each settings file takes them, for a person who keeps the files elsewhere.
#[must_use]
pub fn entries_for_dotfiles(router: &RouterEndpoints) -> String {
    let servers = |entry: fn(&str) -> Value| -> Value {
        let servers = RouterTools::ALL
            .into_iter()
            .map(|tools| (tools.plain_server().to_owned(), entry(router.url(tools))));
        serde_json::json!({"mcpServers": Value::Object(servers.collect())})
    };
    let rules = |rules: Vec<String>| serde_json::json!({"permissions": {"allow": rules}});
    let codex: String = RouterTools::ALL
        .into_iter()
        .map(|tools| {
            let server = switchboard_harness_baseline::codex_server(router.url(tools));
            crate::toml_text::block("", tools.plain_server(), &server) + "\n"
        })
        .collect();
    let file = |name: &str, entries: String| format!("# {name}\n{}\n\n", entries.trim_end());
    [
        file(
            "~/.claude.json",
            format!("{:#}", servers(switchboard_harness_baseline::claude_server)),
        ),
        file(
            "~/.claude/settings.json",
            format!("{:#}", rules(claude_rules().collect())),
        ),
        file("~/.codex/config.toml", codex),
        file(
            "~/.codex/rules/switchboard.rules",
            switchboard_harness_baseline::codex_rules(),
        ),
        file(
            "~/.gemini/config/mcp_config.json",
            format!(
                "{:#}",
                servers(switchboard_harness_baseline::antigravity_server)
            ),
        ),
        file(
            "~/.gemini/antigravity-cli/settings.json",
            format!("{:#}", rules(antigravity_chat_rules().collect())),
        ),
    ]
    .concat()
}

/// The plain servers of the Router that Claude finds in this home. A session with a set of its
/// own switches them off.
#[must_use]
pub fn plain_claude_servers(settings: &PersonalSettings) -> Vec<String> {
    report(settings, HarnessProgram::Claude, None)
        .servers
        .into_iter()
        .filter(|server| matches!(server.state, EntryState::Present | EntryState::HeldBack))
        .map(|server| server.name)
        .collect()
}

/// The person's Antigravity settings, for the rules in them. `Null` where there are none.
///
/// # Errors
/// The text names the file and says why it cannot be read, and nothing of what is in it.
pub fn antigravity_rules_in(settings: &PersonalSettings) -> Result<Value, String> {
    let path = settings.path(HarnessProgram::Antigravity.rules_file());
    let read = || match owner_file::read(&path)? {
        Some(text) if !text.trim().is_empty() => Ok(json_text::read(&text)?),
        Some(_) | None => Ok(Value::Null),
    };
    read().map_err(|problem: FileProblem| format!("{}: {problem}", settings.shown(&path)))
}

#[cfg(test)]
#[path = "setup_report_test.rs"]
mod tests;
