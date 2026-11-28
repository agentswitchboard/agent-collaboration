//! Dispatch for the command groups whose commands reach Central-backed tools.
//!
//! A group's carried commands and its own help run here; every other command in the group
//! falls through to the retired-group refusal.
use std::ffi::OsString;

use crate::{
    post_commands, project_commands, thread_commands, work_trail_commands, workspace_commands,
};

/// One group: its name, the commands it carries, and its runner.
struct LinkCommandGroup {
    name: &'static str,
    commands: &'static [&'static str],
    run: fn(Vec<OsString>) -> i32,
}

const LINK_COMMAND_GROUPS: &[LinkCommandGroup] = &[
    LinkCommandGroup {
        name: "thread",
        commands: thread_commands::THREAD_COMMANDS,
        run: thread_commands::run_thread_command,
    },
    LinkCommandGroup {
        name: "project",
        commands: project_commands::PROJECT_COMMANDS,
        run: project_commands::run_project_command,
    },
    LinkCommandGroup {
        name: "post",
        commands: post_commands::POST_COMMANDS,
        run: post_commands::run_post_command,
    },
    LinkCommandGroup {
        name: "work-trail",
        commands: work_trail_commands::WORK_TRAIL_COMMANDS,
        run: work_trail_commands::run_work_trail_command,
    },
    LinkCommandGroup {
        name: "workspace",
        commands: workspace_commands::WORKSPACE_COMMANDS,
        run: workspace_commands::run_workspace_command,
    },
];

fn carried_group(arguments: &[OsString]) -> Option<&'static LinkCommandGroup> {
    let group = arguments.first()?;
    let group = LINK_COMMAND_GROUPS
        .iter()
        .find(|candidate| group == candidate.name)?;
    arguments
        .get(1)
        .is_none_or(|verb| {
            verb == "--help"
                || verb == "-h"
                || group.commands.iter().any(|command| verb == *command)
        })
        .then_some(group)
}

/// Whether the arguments name a carried command, or a group's own help (`thread`,
/// `thread --help`), which lists its carried commands.
pub fn is_link_command(arguments: &[OsString]) -> bool {
    carried_group(arguments).is_some()
}

/// Runs a carried command and returns its exit code; anything else is a usage error.
pub fn run_link_command(arguments: Vec<OsString>) -> i32 {
    match carried_group(&arguments) {
        Some(group) => (group.run)(arguments),
        None => 2,
    }
}
