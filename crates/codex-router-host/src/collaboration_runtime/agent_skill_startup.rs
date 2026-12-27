//! Puts the skills of this version into the person's own programs once, when the Host starts.
use switchboard_agent_skill::{AgentSkills, SetupReason, SkillReport, SkillState, Unchanged};

/// Beside everything else that the Host does. Nothing waits for it.
pub(crate) fn start(skills: AgentSkills) -> tokio::task::JoinHandle<()> {
    tokio::task::spawn_blocking(move || tell(&skills.setup(SetupReason::RouterStarts)))
}

fn tell(done: &Result<Vec<SkillReport>, Unchanged>) {
    match done {
        Ok(reports) => {
            for report in reports {
                let (program, skill) = (report.program.name(), report.skill);
                let path = report.path.display();
                match &report.state {
                    SkillState::NotUsable(reason) => tracing::warn!(
                        program, skill, %path, %reason,
                        "the Router could not bring a program's skill up to date; the next start tries again"
                    ),
                    SkillState::PersonsOwn => tracing::info!(
                        program, skill, %path,
                        "a program keeps the person's own skill, which the Router does not update"
                    ),
                    SkillState::Current
                    | SkillState::Outdated
                    | SkillState::Missing
                    | SkillState::NotUsed => {}
                }
            }
        }
        Err(Unchanged::NotThisMacsUser(_) | Unchanged::TurnedOff) => {
            tracing::debug!("the Router's skills are not for this home, or turned off");
        }
        Err(problem @ Unchanged::Switch(_)) => {
            tracing::warn!(%problem, "the Router's skills were not set up");
        }
    }
}

#[cfg(test)]
#[path = "agent_skill_startup_test.rs"]
mod tests;
