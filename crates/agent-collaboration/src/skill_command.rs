//! `agent-collaboration skill`: our skills in the person's own agent programs, and their text.
use crate::endpoint_commands::{report_failure, resolve_directory};
use clap::{Args, Parser, Subcommand};
use serde::Serialize;
use std::{ffi::OsString, io::Write as _, path::PathBuf};
use switchboard_agent_skill::{
    AgentSkills, SKILLS, SetupReason, SkillReport, SkillState, SwitchProblem, Unchanged, is_enabled,
};

const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Parser)]
#[command(
    name = "skill",
    about = "The skills that come with the Router, in Claude, Codex, Antigravity and Cursor",
    after_help = "The Router puts them in at each start. A skill that you changed or wrote yourself is never touched."
)]
struct SkillArguments {
    #[command(subcommand)]
    action: SkillAction,
}

#[derive(Subcommand)]
enum SkillAction {
    /// Tell for each program whether it has the text of this version.
    Status {
        #[command(flatten)]
        place: Place,
        #[arg(long)]
        json: bool,
    },
    /// Put the skills in, bring them up to date, and keep them so.
    Setup(Place),
    /// Take out what the Router put in, and leave it out after updates.
    Remove(Place),
    /// Print the text of this version.
    Show {
        /// The skill, such as agent-collaboration.
        skill: String,
        /// One of its references, such as mcp-usage.
        reference: Option<String>,
        #[command(flatten)]
        place: Place,
    },
}

#[derive(Args)]
struct Place {
    #[arg(long, value_name = "PATH")]
    service_directory: Option<PathBuf>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Status<'a> {
    version: &'static str,
    /// `null` when it cannot be read; `problem` then says why.
    enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    problem: Option<String>,
    skills: &'a [SkillReport],
}

pub fn is_skill_command(arguments: &[OsString]) -> bool {
    arguments.first().is_some_and(|group| group == "skill")
}

pub fn run_skill_command(arguments: Vec<OsString>) -> i32 {
    let arguments =
        match crate::automation_argument_feedback::parse_arguments::<SkillArguments>(arguments) {
            Ok(arguments) => arguments,
            Err(code) => return code,
        };
    match arguments.action {
        SkillAction::Status { place, json } => match skills_of(place) {
            Ok(skills) => status(&skills, json),
            Err(message) => report_failure("invalidUsage", &message, 2, json),
        },
        SkillAction::Setup(place) => change(
            place,
            |skills| skills.setup(SetupReason::PersonAsks),
            "The skills are set up. A chat that is open now keeps what it has read.",
        ),
        SkillAction::Remove(place) => change(
            place,
            AgentSkills::remove,
            "The skills are taken out and stay out. `agent-collaboration skill setup` puts them in again.",
        ),
        SkillAction::Show {
            skill,
            reference,
            place,
        } => show(&skill, reference.as_deref(), place),
    }
}

fn skills_of(place: Place) -> Result<AgentSkills, String> {
    let directory = resolve_directory(place.service_directory)?;
    let root = directory
        .parent()
        .ok_or("the service directory is not in a Router's folder")?;
    let home = std::env::var_os("HOME").filter(|home| !home.is_empty());
    let home = home.ok_or("HOME is not set, so there are no programs to look at")?;
    Ok(AgentSkills::new(PathBuf::from(home), root.to_owned()))
}

fn words(state: &SkillState) -> String {
    match state {
        SkillState::Current => "current".to_owned(),
        SkillState::Outdated => "from another version".to_owned(),
        SkillState::Missing => "missing".to_owned(),
        SkillState::PersonsOwn => {
            "your own, left as it is (move it away for ours to come in)".to_owned()
        }
        SkillState::NotUsable(reason) => format!("not usable: {reason}"),
        SkillState::NotUsed => "not used on this Mac".to_owned(),
    }
}

fn lines(reports: &[SkillReport]) -> String {
    reports
        .iter()
        .map(|report| {
            format!(
                "{} {}: {}\n",
                report.program.name(),
                report.skill,
                words(&report.state)
            )
        })
        .collect()
}

fn print(text: &str) -> i32 {
    let mut stdout = std::io::stdout();
    match stdout
        .write_all(text.as_bytes())
        .and_then(|()| stdout.flush())
    {
        Ok(()) => 0,
        Err(_) => 3,
    }
}

fn status(skills: &AgentSkills, json: bool) -> i32 {
    let reports = skills.status();
    let enabled = is_enabled(skills.router_root());
    if json {
        let status = Status {
            version: VERSION,
            enabled: enabled.as_ref().ok().copied(),
            problem: enabled.err().map(|problem| problem.to_string()),
            skills: &reports,
        };
        return match serde_json::to_string_pretty(&status) {
            Ok(text) => print(&(text + "\n")),
            Err(error) => report_failure("unavailable", &error.to_string(), 3, true),
        };
    }
    let enabled = match enabled {
        Ok(true) => "on".to_owned(),
        Ok(false) => "off".to_owned(),
        Err(problem) => problem.to_string(),
    };
    print(&format!(
        "version {VERSION}, setup: {enabled}\n{}",
        lines(&reports)
    ))
}

fn change(
    place: Place,
    act: impl FnOnce(&AgentSkills) -> Result<Vec<SkillReport>, Unchanged>,
    done: &str,
) -> i32 {
    let skills = match skills_of(place) {
        Ok(skills) => skills,
        Err(message) => return report_failure("invalidUsage", &message, 2, false),
    };
    let reports = match act(&skills) {
        Ok(reports) => reports,
        Err(problem) => {
            let code = match &problem {
                Unchanged::Switch(SwitchProblem::Busy | SwitchProblem::Io(_)) => 3,
                Unchanged::Switch(SwitchProblem::Unreadable)
                | Unchanged::NotThisMacsUser(_)
                | Unchanged::TurnedOff => 2,
            };
            return report_failure("unchanged", &problem.to_string(), code, false);
        }
    };
    let printed = print(&lines(&reports));
    if reports
        .iter()
        .any(|report| matches!(report.state, SkillState::NotUsable(_)))
    {
        return report_failure(
            "incomplete",
            "Not every program could be changed.",
            3,
            false,
        );
    }
    printed.max(print(&format!("{done}\n")))
}

fn show(name: &str, reference: Option<&str>, place: Place) -> i32 {
    let Some(skill) = SKILLS.iter().find(|skill| skill.name == name) else {
        let names: Vec<_> = SKILLS.iter().map(|skill| skill.name).collect();
        let message = format!("no skill `{name}`. This version has: {}", names.join(", "));
        return report_failure("invalidUsage", &message, 2, false);
    };
    let Some(text) = skill.text_of(reference) else {
        let names: Vec<_> = skill.references().collect();
        let message = format!(
            "`{name}` has no such reference. It has: {}",
            names.join(", ")
        );
        return report_failure("invalidUsage", &message, 2, false);
    };
    let running = resolve_directory(place.service_directory)
        .ok()
        .and_then(running_version);
    print(&format!("{text}\n{}\n", last_line(running.as_deref())))
}

fn last_line(running: Option<&str>) -> String {
    match running {
        Some(running) if running != VERSION => format!(
            "This text is from version {VERSION}, and the Router that runs is {running}. Some calls can differ until it is started again."
        ),
        Some(_) => format!("This text is from version {VERSION}, the same as the running Router."),
        None => format!("This text is from version {VERSION}."),
    }
}

fn running_version(directory: PathBuf) -> Option<String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()?;
    runtime.block_on(async {
        let client = collaboration_client::CollaborationClient::connect(
            &directory,
            "agent-collaboration-skill",
            VERSION,
        );
        let client = client.await.ok()?;
        Some(client.identity().service_version.clone())
    })
}

#[cfg(test)]
#[path = "skill_command_test.rs"]
mod tests;
