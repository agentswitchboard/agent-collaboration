//! Puts our entries into the person's settings, and takes them out again.

use crate::{
    claude_setup::ClaudeSetup,
    codex_settings::CodexSettings,
    json_settings::JsonSettings,
    owner_file::{self, FileProblem},
    personal_settings::{HarnessProgram, PersonalSettings},
    program_ports::ClaudeServers,
    server_kind::kind_of,
    setup_record::{Added, RecordError, SettingsFile, SetupRecord},
};
use serde_json::{Map, Value};
use std::{path::PathBuf, sync::Arc};
use switchboard_harness_baseline::{
    PlainServer, RouterEndpoints, RouterTools, antigravity_chat_rules, antigravity_server,
    claude_rules, codex_rules, json_server_url,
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

    /// Changes one file. What is ours in it is in the record at every moment.
    fn change_file(
        &self,
        record: &mut SetupRecord,
        file: SettingsFile,
        change: impl Fn(Option<&str>, Added) -> Result<(Option<String>, Added), FileProblem>,
    ) -> Step {
        let path = self.settings.path(file);
        let earlier = record.added(file);
        let changed = owner_file::change(
            &path,
            |text| change(text, earlier.clone()),
            &mut record.log_of(file, &path),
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
            Some(text) if added.whole.as_deref() != Some(text) => {
                // The person can have the same rules in a file of their own.
                let theirs = (Some(text.to_owned()), Added::default());
                (text == codex_rules())
                    .then_some(theirs)
                    .ok_or(FileProblem::PersonsOwn)
            }
            Some(_) | None => {
                let ours = Added {
                    whole: Some(codex_rules()),
                    ..Added::default()
                };
                Ok((ours.whole.clone(), ours))
            }
        });
        vec![servers, rules]
    }

    fn remove_codex_rules(&self, record: &mut SetupRecord) -> Step {
        let file = SettingsFile::CodexRules;
        let was_ours = record.added(file).whole.is_some();
        let is_theirs = std::cell::Cell::new(false);
        self.change_file(record, file, |text, added| {
            let theirs = text.filter(|&text| added.whole.as_deref() != Some(text));
            is_theirs.set(theirs.is_some());
            Ok((theirs.map(str::to_owned), Added::default()))
        })?;
        if was_ours && is_theirs.get() {
            return Err((file, FileProblem::PersonsOwn));
        }
        Ok(())
    }

    fn claude<'a>(&'a self, record: &'a mut SetupRecord) -> ClaudeSetup<'a> {
        ClaudeSetup {
            settings: &self.settings,
            claude: self.claude.as_ref(),
            record,
        }
    }

    async fn remove_from_claude(&self, record: &mut SetupRecord) -> Step {
        let begun = self.claude(record).settle(None).await;
        let removed = match begun {
            Ok(()) => self.claude(record).remove().await,
            Err(problem) => Err(problem),
        };
        removed.map_err(|problem| (SettingsFile::ClaudeServers, problem))
    }

    async fn apply_claude(&self, record: &mut SetupRecord, router: &RouterEndpoints) -> Vec<Step> {
        let begun = self.claude(record).settle(Some(router)).await;
        let servers = begun.and_then(|()| self.claude(record).servers());
        let with_servers = servers
            .as_ref()
            .is_ok_and(|servers| !has_persons_server(servers));
        let rules = self.change_json(record, SettingsFile::ClaudeRules, |file| {
            change_rules(file, claude_rules(), "mcp__agent-router-", with_servers)
        });
        let servers = match servers {
            Err(problem) => Err(problem),
            Ok(_) if with_servers => self.claude(record).place(router).await,
            Ok(_) => self.claude(record).remove().await,
        }
        .map_err(|problem| (SettingsFile::ClaudeServers, problem));
        vec![servers, rules]
    }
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
#[path = "interrupted_setup_test.rs"]
mod interrupted;
#[cfg(test)]
#[path = "harness_setup_test.rs"]
mod tests;
