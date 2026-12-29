//! Dispatch for the command groups whose commands reach Central-backed tools.
//!
//! A group's carried commands and its own help run here; every other command in the group
//! falls through to the retired-group refusal. A carried command given a flag its tool
//! refuses as removed answers as the MCP tool does, from that tool's own removed-input table,
//! before anything is parsed or sent.
use std::ffi::OsString;

use collaboration_client::central_tool_port::RemovedField;
use collaboration_client::switchboard_workspace_ports::link_tool_result::LinkToolOutput;

use crate::link_command::LinkCommand;
use crate::link_command_runner::print_output;
use crate::{
    area_commands, backlog_commands, board_commands, deliverable_commands, dependency_commands,
    inbox_commands, initiative_commands, issue_commands, notice_commands, post_commands,
    project_commands, reference_commands, request_commands, role_commands, thread_commands,
    work_trail_commands, workspace_commands,
};

#[cfg(test)]
#[path = "link_command_groups_test.rs"]
mod tests;

/// One group: its name, the commands it carries, and its runner.
struct LinkCommandGroup {
    name: &'static str,
    commands: &'static [LinkCommand],
    run: fn(Vec<OsString>) -> i32,
}

const LINK_COMMAND_GROUPS: &[LinkCommandGroup] = &[
    LinkCommandGroup {
        name: "board",
        commands: board_commands::BOARD_COMMANDS,
        run: board_commands::run_board_command,
    },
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
    LinkCommandGroup {
        name: "area",
        commands: area_commands::AREA_COMMANDS,
        run: area_commands::run_area_command,
    },
    LinkCommandGroup {
        name: "deliverable",
        commands: deliverable_commands::DELIVERABLE_COMMANDS,
        run: deliverable_commands::run_deliverable_command,
    },
    LinkCommandGroup {
        name: "initiative",
        commands: initiative_commands::INITIATIVE_COMMANDS,
        run: initiative_commands::run_initiative_command,
    },
    LinkCommandGroup {
        name: "issue",
        commands: issue_commands::ISSUE_COMMANDS,
        run: issue_commands::run_issue_command,
    },
    LinkCommandGroup {
        name: "inbox",
        commands: inbox_commands::INBOX_COMMANDS,
        run: inbox_commands::run_inbox_command,
    },
    LinkCommandGroup {
        name: "request",
        commands: request_commands::REQUEST_COMMANDS,
        run: request_commands::run_request_command,
    },
    LinkCommandGroup {
        name: "notice",
        commands: notice_commands::NOTICE_COMMANDS,
        run: notice_commands::run_notice_command,
    },
    LinkCommandGroup {
        name: "role",
        commands: role_commands::ROLE_COMMANDS,
        run: role_commands::run_role_command,
    },
    LinkCommandGroup {
        name: "dependency",
        commands: dependency_commands::DEPENDENCY_COMMANDS,
        run: dependency_commands::run_dependency_command,
    },
    LinkCommandGroup {
        name: "backlog",
        commands: backlog_commands::BACKLOG_COMMANDS,
        run: backlog_commands::run_backlog_command,
    },
    LinkCommandGroup {
        name: "reference",
        commands: reference_commands::REFERENCE_COMMANDS,
        run: reference_commands::run_reference_command,
    },
];

fn carried_group(arguments: &[OsString]) -> Option<&'static LinkCommandGroup> {
    let group = arguments.first()?;
    let group = LINK_COMMAND_GROUPS
        .iter()
        .find(|candidate| group == candidate.name)?;
    // Groups without retired leaves (for example `area`, `deliverable`, `issue` and `request`)
    // always stay in their
    // own clap parser so unknown subcommands print usage instead of launching the TUI picker.
    if !crate::retired_command_groups::is_retired_command_group(group.name) {
        return Some(group);
    }
    arguments
        .get(1)
        .is_none_or(|verb| {
            verb == "--help"
                || verb == "-h"
                || verb == "help"
                || carried_command(group, verb).is_some()
        })
        .then_some(group)
}

fn carried_command(group: &LinkCommandGroup, verb: &OsString) -> Option<&'static LinkCommand> {
    group.commands.iter().find(|command| verb == command.verb)
}

/// Whether the arguments name a carried command, or a group's own help (`thread`,
/// `thread --help`), which lists its carried commands.
pub fn is_link_command(arguments: &[OsString]) -> bool {
    carried_group(arguments).is_some()
}

/// Runs a carried command and returns its exit code; anything else is a usage error.
pub fn run_link_command(arguments: Vec<OsString>) -> i32 {
    let Some(group) = carried_group(&arguments) else {
        return 2;
    };
    let command = arguments
        .get(1)
        .and_then(|verb| carried_command(group, verb));
    if let Some(field) =
        command.and_then(|command| removed_flag(&arguments, command.removed_inputs))
    {
        let json = arguments.iter().any(|argument| argument == "--json");
        return print_output(&LinkToolOutput::removed_input(field), json);
    }
    (group.run)(arguments)
}

/// The first removed input the command's own arguments name as a flag: `--include-redacted`
/// or `--include-redacted=VALUE` for the tool's `includeRedacted`. Arguments after `--` are
/// values, not flags.
fn removed_flag(arguments: &[OsString], removed: &[(&str, RemovedField)]) -> Option<RemovedField> {
    arguments
        .iter()
        .skip(2)
        .take_while(|argument| *argument != "--")
        .filter_map(|argument| argument.to_str()?.strip_prefix("--"))
        .find_map(|flag| {
            let name = flag.split_once('=').map_or(flag, |(name, _)| name);
            removed
                .iter()
                .find(|(input, _)| flag_name(input) == name)
                .map(|(_, field)| *field)
        })
}

/// The command-line flag name of a tool input: `includeRedacted` becomes `include-redacted`.
fn flag_name(input: &str) -> String {
    let mut flag = String::with_capacity(input.len() + 4);
    for character in input.chars() {
        if character.is_ascii_uppercase() {
            flag.push('-');
            flag.push(character.to_ascii_lowercase());
        } else {
            flag.push(character);
        }
    }
    flag
}
