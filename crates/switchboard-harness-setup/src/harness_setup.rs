//! Puts our entries into the person's settings, and takes them out again.

use crate::{
    codex_settings::CodexSettings,
    json_settings::JsonSettings,
    json_text,
    owner_file::{self, FileProblem},
    personal_settings::{HarnessProgram, PersonalSettings},
    program_ports::ClaudeServers,
    server_kind::kind_of,
    setup_record::{Added, Emptiness, RecordError, SettingsFile, SetupRecord},
};
use serde_json::{Map, Value};
use std::{path::PathBuf, sync::Arc};
use switchboard_harness_baseline::{
    PlainServer, RouterEndpoints, RouterTools, antigravity_chat_rules, antigravity_server,
    claude_rules, claude_server, codex_rules, json_server_url,
};

/// One of the person's files or programs that did not take our entries.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
#[error("{program}: {place}: {reason}", program = .program.name())]
pub struct SetupProblem {
    pub program: HarnessProgram,
    pub place: String,
    pub reason: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SetupOutcome {
    /// Everything that could be done was done.
    Done(Vec<SetupProblem>),
    /// The person has turned the setup off.
    TurnedOff,
}

/// Who asked for it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SetupReason {
    /// The Router starts. A person's "off" holds.
    RouterStarts,
    /// The person asks for it, which also turns it on.
    PersonAsks,
}

pub struct HarnessSetup {
    /// The Router's own folder.
    pub root: PathBuf,
    pub settings: PersonalSettings,
    pub claude: Arc<dyn ClaudeServers>,
}

type Step = Result<(), (SettingsFile, FileProblem)>;

impl HarnessSetup {
    /// Puts in what is missing. What one program refuses does not hold up the others.
    ///
    /// # Errors
    /// Another setup runs, or the record of what is ours cannot be used. Nothing was changed.
    pub async fn apply(
        &self,
        router: &RouterEndpoints,
        reason: SetupReason,
    ) -> Result<SetupOutcome, RecordError> {
        let mut record = SetupRecord::open(&self.root)?;
        match reason {
            SetupReason::RouterStarts if !record.is_enabled() => {
                return Ok(SetupOutcome::TurnedOff);
            }
            SetupReason::RouterStarts => {}
            SetupReason::PersonAsks => record
                .set_enabled(true)
                .map_err(|problem| RecordError::Unusable(problem.to_string()))?,
        }
        let mut problems = Vec::new();
        for program in HarnessProgram::ALL {
            if !self.settings.uses(program) {
                continue;
            }
            let steps = match program {
                HarnessProgram::Claude => self.apply_claude(&mut record, router).await,
                HarnessProgram::Codex => self.apply_codex(&mut record, router),
                HarnessProgram::Antigravity => self.apply_antigravity(&mut record, router),
            };
            self.collect(program, steps, &mut problems);
        }
        Ok(SetupOutcome::Done(problems))
    }

    /// Takes out everything that is ours, and stays off until the person asks again.
    ///
    /// # Errors
    /// Another setup runs, or the record of what is ours cannot be used. Nothing was changed.
    pub async fn undo(&self) -> Result<Vec<SetupProblem>, RecordError> {
        let mut record = SetupRecord::open(&self.root)?;
        record
            .set_enabled(false)
            .map_err(|problem| RecordError::Unusable(problem.to_string()))?;
        let mut problems = Vec::new();
        for program in HarnessProgram::ALL {
            let servers = match program {
                HarnessProgram::Claude => self.remove_from_claude(&mut record).await,
                HarnessProgram::Codex => self.change_codex(&mut record, |codex| {
                    Ok(codex.remove_servers(|name, url| kind_of(None, name, url))?)
                }),
                HarnessProgram::Antigravity => {
                    self.change_json(&mut record, SettingsFile::AntigravityServers, |file| {
                        file.remove_servers(|name, url| kind_of(None, name, url))?;
                        file.forget_containers();
                        Ok(())
                    })
                }
            };
            let rules = match program {
                HarnessProgram::Codex => self.remove_codex_rules(&mut record),
                HarnessProgram::Claude | HarnessProgram::Antigravity => {
                    self.change_json(&mut record, program.rules_file(), |file| {
                        file.disallow(|_| true)?;
                        file.forget_containers();
                        Ok(())
                    })
                }
            };
            self.collect(program, [servers, rules], &mut problems);
        }
        Ok(problems)
    }

    fn collect(
        &self,
        program: HarnessProgram,
        steps: impl IntoIterator<Item = Step>,
        problems: &mut Vec<SetupProblem>,
    ) {
        problems.extend(
            steps
                .into_iter()
                .filter_map(Result::err)
                .map(|(file, problem)| SetupProblem {
                    program,
                    place: self.settings.shown(&self.settings.path(file)),
                    reason: problem.to_string(),
                }),
        );
    }

    /// Changes one file. What is ours in it is written down before the file is replaced.
    fn change_file(
        &self,
        record: &mut SetupRecord,
        file: SettingsFile,
        change: impl Fn(Option<&str>, Added) -> Result<(Option<String>, Added), FileProblem>,
    ) -> Step {
        let path = self.settings.path(file);
        let earlier = record.added(file);
        let record = std::cell::RefCell::new(record);
        let changed = owner_file::change(
            &path,
            |text| {
                let (after, added) = change(text, earlier.clone())?;
                let is_new = after.as_deref() != text;
                Ok((after, (added, is_new)))
            },
            |(added, is_new)| {
                let mut record = record.borrow_mut();
                if *is_new {
                    record.keep_first_copy(file, &path)?;
                }
                record.set_added(file, added)
            },
        );
        changed.map(drop).map_err(|problem| (file, problem))
    }

    fn change_json(
        &self,
        record: &mut SetupRecord,
        file: SettingsFile,
        change: impl Fn(&mut JsonSettings) -> Result<(), FileProblem>,
    ) -> Step {
        self.change_file(record, file, |text, added| {
            let mut settings = JsonSettings::open(text, added);
            change(&mut settings)?;
            Ok(settings.finish())
        })
    }

    fn change_codex(
        &self,
        record: &mut SetupRecord,
        change: impl Fn(&mut CodexSettings) -> Result<(), FileProblem>,
    ) -> Step {
        self.change_file(record, SettingsFile::CodexServers, |text, added| {
            let mut settings = CodexSettings::open(text, added);
            change(&mut settings)?;
            Ok(settings.finish())
        })
    }

    fn apply_antigravity(&self, record: &mut SetupRecord, router: &RouterEndpoints) -> Vec<Step> {
        let kind = |name: &str, url: Option<&str>| kind_of(Some(router), name, url);
        let wanted: Vec<_> = RouterTools::ALL
            .into_iter()
            .map(|tools| {
                (
                    tools.plain_server(),
                    router.url(tools),
                    antigravity_server(router.url(tools)),
                )
            })
            .collect();
        let has_persons = std::cell::Cell::new(false);
        let servers = self.change_json(record, SettingsFile::AntigravityServers, |file| {
            has_persons.set(has_persons_server(&file.servers()?));
            if has_persons.get() {
                file.remove_servers(kind)?;
            } else {
                file.place_servers(&wanted, kind)?;
            }
            Ok(())
        });
        // Rules for servers that are not ours, or not there, are not written.
        let with_servers = servers.is_ok() && !has_persons.get();
        let rules = self.change_json(record, SettingsFile::AntigravityRules, |file| {
            change_rules(file, antigravity_chat_rules(), "mcp(", with_servers)
        });
        vec![servers, rules]
    }

    fn apply_codex(&self, record: &mut SetupRecord, router: &RouterEndpoints) -> Vec<Step> {
        let kind = |name: &str, url: Option<&str>| kind_of(Some(router), name, url);
        let wanted: Vec<_> = RouterTools::ALL
            .into_iter()
            .map(|tools| (tools.plain_server(), router.url(tools)))
            .collect();
        let servers = self.change_codex(record, |codex| {
            if codex.has_persons_server()? {
                codex.remove_servers(kind)?;
            } else {
                codex.place_servers(&wanted, kind)?;
            }
            Ok(())
        });
        let rules = self.change_file(record, SettingsFile::CodexRules, |text, added| match text {
            Some(text) if added.before.is_none() && text != codex_rules() => {
                Err(FileProblem::PersonsOwn)
            }
            Some(_) if added.before.is_none() => Ok((text.map(str::to_owned), added)),
            Some(_) | None => Ok((
                Some(codex_rules()),
                Added {
                    before: Some(Emptiness::Missing),
                    ..Added::default()
                },
            )),
        });
        vec![servers, rules]
    }

    fn remove_codex_rules(&self, record: &mut SetupRecord) -> Step {
        self.change_file(record, SettingsFile::CodexRules, |text, added| {
            let kept = text.filter(|_| added.before.is_none());
            Ok((kept.map(str::to_owned), Added::default()))
        })
    }

    async fn apply_claude(&self, record: &mut SetupRecord, router: &RouterEndpoints) -> Vec<Step> {
        let servers = self.claude_servers();
        let with_servers = servers
            .as_ref()
            .is_ok_and(|servers| !has_persons_server(servers));
        let rules = self.change_json(record, SettingsFile::ClaudeRules, |file| {
            change_rules(file, claude_rules(), "mcp__agent-router-", with_servers)
        });
        let servers = match servers {
            Err(step) => Err(step),
            Ok(_) if !with_servers => self.remove_from_claude(record).await,
            Ok(servers) => self.place_in_claude(record, router, &servers).await,
        };
        vec![servers, rules]
    }

    /// The servers that Claude has for every folder.
    fn claude_servers(&self) -> Result<Map<String, Value>, (SettingsFile, FileProblem)> {
        let file = SettingsFile::ClaudeServers;
        let read = || {
            let Some(text) = owner_file::read(&self.settings.path(file))? else {
                return Ok(Map::new());
            };
            match json_text::read(&text)?
                .get_mut("mcpServers")
                .map(Value::take)
            {
                None => Ok(Map::new()),
                Some(Value::Object(servers)) => Ok(servers),
                Some(_) => Err(FileProblem::UnknownForm),
            }
        };
        read().map_err(|problem| (file, problem))
    }

    async fn place_in_claude(
        &self,
        record: &mut SetupRecord,
        router: &RouterEndpoints,
        servers: &Map<String, Value>,
    ) -> Step {
        let file = SettingsFile::ClaudeServers;
        let mut added = record.added(file);
        added.servers.retain(|name, _| servers.contains_key(name));
        for tools in RouterTools::ALL {
            let (name, url) = (tools.plain_server(), router.url(tools));
            let (entry, had) = match servers.get(name) {
                None => {
                    added.servers.insert(name.to_owned(), String::new());
                    (claude_server(url), None)
                }
                Some(found) => {
                    let old = json_server_url(found);
                    let (PlainServer::Earlier, Some(old)) = (kind_of(Some(router), name, old), old)
                    else {
                        continue;
                    };
                    if !added.servers.contains_key(name) {
                        let corrected = &mut added.corrected;
                        corrected.entry(name.to_owned()).or_insert(old.to_owned());
                    }
                    (with_url(found, url), Some(found))
                }
            };
            record
                .keep_first_copy(file, &self.settings.path(file))
                .and_then(|()| record.set_added(file, &added))
                .map_err(|problem| (file, problem))?;
            self.put_in_claude(name, &entry, had)
                .await
                .map_err(|problem| (file, problem))?;
        }
        record
            .set_added(file, &added)
            .map_err(|problem| (file, problem))
    }

    /// Claude has no way to change a server, so a present one is taken out first. If the new
    /// one is refused, the old one goes back.
    async fn put_in_claude(
        &self,
        name: &str,
        entry: &Value,
        had: Option<&Value>,
    ) -> Result<(), FileProblem> {
        let said =
            |action: &str, reason: String| FileProblem::Program(format!("{action}: {reason}"));
        if had.is_some() {
            let removed = self.claude.remove(name).await;
            removed.map_err(|reason| said("claude mcp remove", reason))?;
        }
        let Err(reason) = self.claude.add(name, entry).await else {
            return Ok(());
        };
        if let Some(had) = had
            && let Err(again) = self.claude.add(name, had).await
        {
            return Err(FileProblem::Program(format!(
                "claude mcp add-json: {reason}. {name} was taken out for its new address and could not be put back: {again}"
            )));
        }
        Err(said("claude mcp add-json", reason))
    }

    async fn remove_from_claude(&self, record: &mut SetupRecord) -> Step {
        let file = SettingsFile::ClaudeServers;
        let mut added = record.added(file);
        if added == Added::default() {
            return Ok(());
        }
        let servers = self.claude_servers()?;
        let is_router = |name: &str| {
            servers
                .get(name)
                .filter(|entry| kind_of(None, name, json_server_url(entry)) != PlainServer::Persons)
        };
        for name in added.servers.clone().into_keys() {
            if is_router(&name).is_some() {
                let removed = self.claude.remove(&name).await;
                removed.map_err(|reason| {
                    (
                        file,
                        FileProblem::Program(format!("claude mcp remove: {reason}")),
                    )
                })?;
            }
            added.servers.remove(&name);
            record
                .set_added(file, &added)
                .map_err(|problem| (file, problem))?;
        }
        for (name, old) in added.corrected.clone() {
            if let Some(entry) = is_router(&name) {
                self.put_in_claude(&name, &with_url(entry, &old), Some(entry))
                    .await
                    .map_err(|problem| (file, problem))?;
            }
            added.corrected.remove(&name);
            record
                .set_added(file, &added)
                .map_err(|problem| (file, problem))?;
        }
        Ok(())
    }
}

fn with_url(entry: &Value, url: &str) -> Value {
    let mut entry = entry.clone();
    if let Some(place) = entry.get_mut("url") {
        *place = Value::from(url);
    }
    entry
}

/// Whether the person has a server of their own under one of the plain names. Then none of
/// ours is written: a rule for our name would hold for theirs.
fn has_persons_server(servers: &Map<String, Value>) -> bool {
    RouterTools::ALL.into_iter().any(|tools| {
        let name = tools.plain_server();
        servers.get(name).is_some_and(|entry| {
            kind_of(None, name, json_server_url(entry)) == PlainServer::Persons
        })
    })
}

fn change_rules(
    file: &mut JsonSettings,
    rules: impl Iterator<Item = String>,
    for_servers: &str,
    with_servers: bool,
) -> Result<(), FileProblem> {
    if !with_servers {
        file.disallow(|rule| rule.starts_with(for_servers))?;
    }
    let rules: Vec<_> = rules
        .filter(|rule| with_servers || !rule.starts_with(for_servers))
        .collect();
    Ok(file.allow(&rules)?)
}

#[cfg(test)]
#[path = "harness_setup_test.rs"]
mod tests;
