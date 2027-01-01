//! Whether a program that asks for the Router's tools is a session that a Router started, told
//! by the programs it stands below.

use std::path::Path;

/// One running program: its process number, the name of the file it was started from, and that
/// file if it is known.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RunningProgram<'a> {
    pub process: i32,
    pub name: &'a str,
    pub file: Option<&'a Path>,
    /// A program of another user of this Mac started none of this user's sessions.
    pub is_of_this_user: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RouterDescent {
    /// A session that a Router started, this one or another. It has the session set.
    BelowARouter,
    /// No Router stands above it.
    NotBelowARouter,
    /// It cannot be said. The program is then treated as one that no Router started. `why` names
    /// the programs with their process numbers, so it is the same for each request of one run.
    Unknown { why: String },
}

/// Judges the programs from the one that asks up to the first one of the Mac. `reaches_the_top`
/// is false when some of them could not be read.
///
/// The ways in which a Router starts a session are listed; everything else below a Router is
/// unknown. The person's own Codex chats are the reason: they run in the Codex server that all
/// chats share, which a Router starts, and have no other tools than the plain set. A program
/// that an agent starts has no session set either. A shell in between does not tell it apart,
/// because a shell can replace itself with the last command it runs.
#[must_use]
pub fn router_descent(programs: &[RunningProgram<'_>], reaches_the_top: bool) -> RouterDescent {
    let started_by_a_router = match programs {
        // `agy acp --process-per-session`: the Router starts the front process, which starts one
        // worker for each session. The front runs no session and no command of an agent, so a
        // program that an agent starts stands below a worker, at least one step further down.
        [asks, front, above, ..] if is_antigravity(asks) && is_antigravity(front) => {
            is_router(above)
        }
        [asks, above, ..] if is_antigravity(asks) => is_router(above),
        [asks, adapter, above, ..] if is_claude(asks) => adapter.name == "node" && is_router(above),
        _ => false,
    };
    if started_by_a_router {
        return RouterDescent::BelowARouter;
    }
    let chain: Vec<_> = programs.iter().map(numbered).collect();
    let chain = chain.join(" < ");
    if programs.iter().any(is_router) {
        let why = format!("not a way a Router starts a session: {chain}");
        return RouterDescent::Unknown { why };
    }
    if reaches_the_top {
        return RouterDescent::NotBelowARouter;
    }
    let why = format!("the programs above cannot be read: {chain}");
    RouterDescent::Unknown { why }
}

fn numbered(program: &RunningProgram<'_>) -> String {
    format!("{}({})", program.name, program.process)
}

fn is_router(program: &RunningProgram<'_>) -> bool {
    program.name == "codex-router" && program.is_of_this_user
}

fn is_antigravity(program: &RunningProgram<'_>) -> bool {
    program.name == "agy"
}

/// Claude Code's own installation names its file after the version: `claude/versions/2.1.358`.
pub(crate) fn is_claude(program: &RunningProgram<'_>) -> bool {
    let versions = program.file.and_then(Path::parent);
    program.name == "claude"
        || versions.is_some_and(|folder| folder.ends_with(Path::new("claude/versions")))
}

#[cfg(test)]
#[path = "router_descent_test.rs"]
mod tests;
