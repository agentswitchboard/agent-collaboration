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
                if let SkillState::NotUsable(reason) = &report.state {
                    tracing::warn!(
                        program = report.program.name(),
                        skill = report.skill,
                        %reason,
                        "a program did not get the Router's skill; `agent-collaboration skill status` tells more, and the next start tries again"
                    );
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
