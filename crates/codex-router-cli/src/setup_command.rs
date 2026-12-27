//! `codex-router setup`: our tools and commands in the person's Claude, Codex and Antigravity.

use crate::{CliContext, doctor_command::running_router_endpoints};
use clap::{Parser, Subcommand};
use router_clock::RuntimeClock;
use serde::Serialize;
use std::{
    ffi::OsString,
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
};
use switchboard_harness_setup::{
    CodexCommand, EntryState, HarnessProgram, HarnessSetup, PersonalSettings, Program,
    ProgramReport, RecordError, SetupOutcome, SetupReason, check_codex_rules, entries_for_dotfiles,
    is_enabled, report,
};

#[derive(Debug, thiserror::Error)]
pub enum SetupCommandError {
    #[error("{0}")]
    Arguments(String),
    #[error("HOME is not set, so there are no settings to look at")]
    NoHome,
    #[error("the Router does not run, so its address is not known; start it, then run this again")]
    RouterNotRunning,
    #[error(
        "this is not the installed Router of this Mac, so it does not change your own settings; use the installed `codex-router`"
    )]
    NotInstalled,
    #[error(transparent)]
    Record(#[from] RecordError),
    #[error("{0} of the settings were not changed; see above")]
    Incomplete(usize),
    #[error("failed to write the answer: {0}")]
    Stdout(#[from] std::io::Error),
    #[error("failed to render the answer as JSON: {0}")]
    Json(#[from] serde_json::Error),
}

#[derive(Clone, Debug, Eq, Parser, PartialEq)]
#[command(
    name = "setup",
    disable_help_subcommand = true,
    about = "Put the Router's tools and commands into Claude, Codex and Antigravity, so that they work without a question",
    after_help = "The Router does this by itself at each start. Your own entries and deny rules stay as they are."
)]
pub(crate) struct SetupCommand {
    #[command(subcommand)]
    action: SetupAction,
    /// Router state directory.
    #[arg(long, global = true, value_name = "PATH")]
    pub router_root: Option<PathBuf>,
}

#[derive(Clone, Debug, Eq, PartialEq, Subcommand)]
enum SetupAction {
    /// Show what of ours is in each program's settings, and what is in the way.
    Show {
        /// Print our entries instead, for your dotfiles.
        #[arg(long, conflicts_with = "json")]
        print: bool,
        #[arg(long)]
        json: bool,
    },
    /// Put in what is missing, and turn the setup on.
    Apply,
    /// Take out what the Router added, and turn the setup off.
    Undo,
}

pub(crate) enum SetupParseOutcome {
    Run(SetupCommand),
    Help(String),
}

impl SetupCommand {
    pub(crate) fn parse(arguments: Vec<OsString>) -> Result<SetupParseOutcome, SetupCommandError> {
        let arguments = [vec![OsString::from("setup")], arguments].concat();
        match Self::try_parse_from(arguments) {
            Ok(command) => Ok(SetupParseOutcome::Run(command)),
            Err(error)
                if matches!(
                    error.kind(),
                    clap::error::ErrorKind::DisplayHelp
                        | clap::error::ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand
                ) =>
            {
                Ok(SetupParseOutcome::Help(error.to_string()))
            }
            Err(error) => Err(SetupCommandError::Arguments(error.to_string())),
        }
    }
}

#[derive(Serialize)]
struct Shown<'a> {
    enabled: bool,
    programs: &'a [ProgramReport],
}

/// The settings of the person whose environment this is.
pub(crate) fn personal_settings(context: &CliContext) -> Option<PersonalSettings> {
    let settings = PersonalSettings::in_home(PathBuf::from(context.env_var("HOME")?));
    Some(match context.env_var("CODEX_HOME") {
        Some(home) if !home.is_empty() => settings.with_codex_home(PathBuf::from(home)),
        Some(_) | None => settings,
    })
}

/// What is there of ours for each program. It changes nothing.
pub(crate) async fn program_reports(
    context: &CliContext,
    router: Option<&switchboard_harness_baseline::RouterEndpoints>,
    clock: Arc<dyn RuntimeClock>,
) -> Vec<ProgramReport> {
    let Some(settings) = personal_settings(context) else {
        return Vec::new();
    };
    let mut reports = HarnessProgram::ALL.map(|program| report(&settings, program, router));
    let executable =
        codex_native_integration::CodexPaths::from_codex_home(settings.codex_home().to_owned())
            .managed_executable();
    for report in &mut reports {
        if report.program == HarnessProgram::Codex {
            let check = CodexCommand {
                program: Program {
                    executable: executable.clone(),
                    clock: clock.clone(),
                },
            };
            check_codex_rules(&settings, &check, report).await;
        }
    }
    reports.into()
}

/// A debug build and a Router with another folder leave the settings of this Mac's user alone.
/// In a home of its own, as a test has it, there is nobody's work to protect.
fn may_change(context: &CliContext, root: &Path) -> bool {
    let owner = nix::unistd::User::from_uid(nix::unistd::getuid())
        .ok()
        .flatten()
        .map(|user| user.dir);
    let home = context.env_var("HOME").map(PathBuf::from);
    let (Some(owner), Some(home)) = (owner, home) else {
        return false;
    };
    let settings = personal_settings(context);
    let is_in_owners_home = same_folder(&home, &owner)
        || settings.is_none_or(|settings| lies_in(settings.codex_home(), &owner));
    let is_installed =
        !cfg!(debug_assertions) && same_folder(root, &home.join(crate::DEFAULT_ROUTER_ROOT_DIR));
    !is_in_owners_home || is_installed
}

/// Whether `path` is `folder` or below it, also through a link, and also when it is not there
/// yet. A path of which nothing can be found counts as being there.
fn lies_in(path: &Path, folder: &Path) -> bool {
    let Ok(folder) = folder.canonicalize() else {
        return true;
    };
    path.ancestors()
        .find_map(|there| there.canonicalize().ok())
        .is_none_or(|there| there.starts_with(folder))
}

/// Whether two paths name one folder, also through a link.
fn same_folder(one: &Path, other: &Path) -> bool {
    one == other
        || one
            .canonicalize()
            .is_ok_and(|one| other.canonicalize().is_ok_and(|other| one == other))
}

pub(crate) async fn run_setup_command(
    command: SetupCommand,
    root: &Path,
    context: &CliContext,
    clock: Arc<dyn RuntimeClock>,
    stdout: &mut impl Write,
) -> Result<(), SetupCommandError> {
    let router = running_router_endpoints(root).await;
    run_with_router(command, root, router, context, clock, stdout).await
}

async fn run_with_router(
    command: SetupCommand,
    root: &Path,
    router: Option<switchboard_harness_baseline::RouterEndpoints>,
    context: &CliContext,
    clock: Arc<dyn RuntimeClock>,
    stdout: &mut impl Write,
) -> Result<(), SetupCommandError> {
    let settings = personal_settings(context).ok_or(SetupCommandError::NoHome)?;
    if let SetupAction::Show { print, json } = command.action {
        if print {
            let router = router.ok_or(SetupCommandError::RouterNotRunning)?;
            stdout.write_all(entries_for_dotfiles(&router).as_bytes())?;
            return Ok(stdout.flush()?);
        }
        let enabled = is_enabled(root)?;
        let programs = program_reports(context, router.as_ref(), clock).await;
        if json {
            let shown = Shown {
                enabled,
                programs: &programs,
            };
            serde_json::to_writer_pretty(&mut *stdout, &shown)?;
            writeln!(stdout)?;
        } else {
            writeln!(stdout, "setup: {}", if enabled { "on" } else { "off" })?;
            write_reports(stdout, "", &programs)?;
        }
        return Ok(stdout.flush()?);
    }
    if !may_change(context, root) {
        return Err(SetupCommandError::NotInstalled);
    }
    let setup = HarnessSetup {
        root: root.to_owned(),
        claude: codex_router_host::claude_servers_of(&settings, clock),
        settings,
    };
    let (problems, done) = if command.action == SetupAction::Undo {
        (
            setup.undo().await?,
            "What the Router had added is taken out, and the setup is off. `codex-router setup apply` turns it on again.",
        )
    } else {
        let router = router.ok_or(SetupCommandError::RouterNotRunning)?;
        let problems = match setup.apply(&router, SetupReason::PersonAsks).await? {
            SetupOutcome::Done(problems) => problems,
            SetupOutcome::TurnedOff => Vec::new(),
        };
        (
            problems,
            "The Router's tools and commands are set up. Programs that are open now see them after they are opened again.",
        )
    };
    for problem in &problems {
        writeln!(stdout, "{problem}")?;
    }
    if problems.is_empty() {
        writeln!(stdout, "{done}")?;
        return Ok(stdout.flush()?);
    }
    stdout.flush()?;
    Err(SetupCommandError::Incomplete(problems.len()))
}

const fn state_words(state: EntryState) -> Option<&'static str> {
    match state {
        EntryState::Present => None,
        EntryState::Missing => Some("missing"),
        EntryState::EarlierAddress => Some("has an earlier address of this Router"),
        EntryState::HeldBack => Some("held back by your own settings"),
        EntryState::Persons => Some("is a server of your own, so ours are left out"),
    }
}

/// One line for each program, and one for each entry that is not simply there.
pub(crate) fn write_reports(
    stdout: &mut impl Write,
    indent: &str,
    reports: &[ProgramReport],
) -> std::io::Result<()> {
    for report in reports {
        let name = report.program.name();
        if !report.used {
            writeln!(stdout, "{indent}{name}: not used on this Mac")?;
            continue;
        }
        let present = |entries: &[switchboard_harness_setup::Entry]| {
            let there = entries
                .iter()
                .filter(|entry| entry.state == EntryState::Present);
            format!("{} of {}", there.count(), entries.len())
        };
        writeln!(
            stdout,
            "{indent}{name}: {} servers, {} rules",
            present(&report.servers),
            present(&report.rules)
        )?;
        for entry in report.servers.iter().chain(&report.rules) {
            if let Some(words) = state_words(entry.state) {
                writeln!(stdout, "{indent}  {}: {words}", entry.name)?;
            }
        }
        for rule in &report.rules_without_server {
            writeln!(
                stdout,
                "{indent}  {rule}: does nothing, its server is not there"
            )?;
        }
        for problem in &report.problems {
            writeln!(stdout, "{indent}  {problem}")?;
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "setup_command_test.rs"]
mod tests;
