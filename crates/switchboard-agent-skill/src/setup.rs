//! Our skills in all programs of one home.
use crate::{
    AgentProgram, SKILLS, Skill,
    mac_owner::{NotThisMacsUser, may_change},
    skill_folder::{self, Found},
    skill_texts::DROPPED,
    switch::{Switch, SwitchProblem},
};
use serde::Serialize;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

/// How one skill stands in one program.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", tag = "state", content = "reason")]
pub enum SkillState {
    /// The text of this version.
    Current,
    /// Ours, from another version.
    Outdated,
    Missing,
    /// The person has something of their own there. It is left as it is.
    PersonsOwn,
    /// It cannot be read or written.
    NotUsable(String),
    /// The program was never used here.
    NotUsed,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillReport {
    pub program: AgentProgram,
    pub skill: &'static str,
    pub path: PathBuf,
    #[serde(flatten)]
    pub state: SkillState,
}

/// Who asked for it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SetupReason {
    /// The Router starts. A person's "off" holds.
    RouterStarts,
    /// The person asks for it, which also turns it on.
    PersonAsks,
}

/// Why nothing was done at all.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum Unchanged {
    #[error("the person has turned the skills off")]
    TurnedOff,
    #[error(transparent)]
    NotThisMacsUser(#[from] NotThisMacsUser),
    #[error(transparent)]
    Switch(#[from] SwitchProblem),
}

/// The skills of this version, for the programs below one home.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AgentSkills {
    home: PathBuf,
    router_root: PathBuf,
    skills: &'static [Skill],
    dropped: &'static [&'static str],
}

impl AgentSkills {
    #[must_use]
    pub const fn new(home: PathBuf, router_root: PathBuf) -> Self {
        Self {
            home,
            router_root,
            skills: SKILLS,
            dropped: DROPPED,
        }
    }

    #[must_use]
    pub fn router_root(&self) -> &Path {
        &self.router_root
    }

    /// How each skill stands in each program. It changes nothing.
    #[must_use]
    pub fn status(&self) -> Vec<SkillReport> {
        self.each(|folder, skill| {
            Ok(match skill_folder::look(folder)? {
                Found::Nothing => SkillState::Missing,
                Found::Persons => SkillState::PersonsOwn,
                Found::Ours(had) if had == skill_folder::wanted(skill) => SkillState::Current,
                Found::Ours(_) => SkillState::Outdated,
            })
        })
    }

    /// Puts in what is missing and brings ours up to date. What the person has stays, and what
    /// one program refuses does not hold up the others.
    ///
    /// # Errors
    /// Nothing was done.
    pub fn setup(&self, reason: SetupReason) -> Result<Vec<SkillReport>, Unchanged> {
        may_change(&self.home, &self.router_root)?;
        let mut switch = Switch::hold(&self.router_root)?;
        match reason {
            SetupReason::RouterStarts if !switch.is_enabled() => return Err(Unchanged::TurnedOff),
            SetupReason::RouterStarts => {}
            SetupReason::PersonAsks => switch.set(true)?,
        }
        let mut reports = self.each(|folder, skill| {
            let had = match skill_folder::look(folder)? {
                Found::Persons => return Ok(SkillState::PersonsOwn),
                Found::Nothing => BTreeMap::new(),
                Found::Ours(had) => had,
            };
            let wanted = skill_folder::wanted(skill);
            if had != wanted {
                skill_folder::replace(folder, &had, &wanted)?;
            }
            Ok(SkillState::Current)
        });
        reports.extend(self.take_out_dropped());
        Ok(reports)
    }

    /// Takes out what is ours, and stays off until the person asks again.
    ///
    /// # Errors
    /// Nothing was done.
    pub fn remove(&self) -> Result<Vec<SkillReport>, Unchanged> {
        may_change(&self.home, &self.router_root)?;
        // Held until the last file is out, or a setup could put them in between.
        let mut switch = Switch::hold(&self.router_root)?;
        switch.set(false)?;
        let mut reports = self.each(|folder, _| {
            Ok(match skill_folder::look(folder)? {
                Found::Persons => SkillState::PersonsOwn,
                Found::Nothing => SkillState::Missing,
                Found::Ours(had) => {
                    skill_folder::replace(folder, &had, &BTreeMap::new())?;
                    SkillState::Missing
                }
            })
        });
        reports.extend(self.take_out_dropped());
        Ok(reports)
    }

    fn each(&self, act: impl Fn(&Path, &Skill) -> std::io::Result<SkillState>) -> Vec<SkillReport> {
        let mut reports = Vec::new();
        for program in AgentProgram::ALL {
            let skills = program.skills_folder(&self.home);
            for skill in self.skills {
                let path = skills.join(skill.name);
                let state = if !program.is_used(&self.home) {
                    SkillState::NotUsed
                } else if skill_folder::is_anothers(&skills) {
                    SkillState::NotUsable("its folder is not one of this user".to_owned())
                } else {
                    act(&path, skill)
                        .unwrap_or_else(|error| SkillState::NotUsable(error.to_string()))
                };
                reports.push(SkillReport {
                    program,
                    skill: skill.name,
                    path,
                    state,
                });
            }
        }
        reports
    }

    /// The skills that this version has no more. Reports only what cannot be taken out; the next
    /// setup tries it again.
    fn take_out_dropped(&self) -> Vec<SkillReport> {
        let mut left = Vec::new();
        for program in AgentProgram::ALL {
            let skills = program.skills_folder(&self.home);
            if skill_folder::is_anothers(&skills) {
                continue;
            }
            for skill in self.dropped {
                let path = skills.join(skill);
                let out = skill_folder::look(&path).and_then(|found| match found {
                    Found::Ours(had) => skill_folder::replace(&path, &had, &BTreeMap::new()),
                    Found::Nothing | Found::Persons => Ok(()),
                });
                if let Err(error) = out {
                    let reason = format!("it is of an earlier version and cannot go: {error}");
                    left.push(SkillReport {
                        program,
                        skill,
                        path,
                        state: SkillState::NotUsable(reason),
                    });
                }
            }
        }
        left
    }
}

#[cfg(test)]
#[path = "setup_test.rs"]
mod tests;
