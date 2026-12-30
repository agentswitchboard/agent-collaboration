//! Which program holds the other end of a loopback TCP connection, and which programs it
//! stands below. A description, not a proof: every program can be given every name.

use std::net::SocketAddr;
use std::path::PathBuf;

/// A connection that a listener of this program has accepted.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LoopbackConnection {
    pub caller: SocketAddr,
    pub listener: SocketAddr,
}

/// One run of a program. macOS gives a process number again; the start time tells the runs
/// apart.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ProgramRun {
    pub(crate) process: i32,
    pub(crate) started: StartTime,
}

impl ProgramRun {
    pub const fn new(process: i32, started_seconds: u64, started_microseconds: u64) -> Self {
        Self {
            process,
            started: StartTime {
                seconds: started_seconds,
                microseconds: started_microseconds,
            },
        }
    }
    pub const fn process_id(self) -> i32 {
        self.process
    }
    pub const fn started_seconds(self) -> u64 {
        self.started.seconds
    }
    pub const fn started_microseconds(self) -> u64 {
        self.started.microseconds
    }
}

pub fn process_run(process_id: i32) -> Result<Option<ProgramRun>, CallerUnknown> {
    #[cfg(target_os = "macos")]
    return Ok(crate::macos_processes::run_of(process_id));
    #[cfg(not(target_os = "macos"))]
    {
        let _ = process_id;
        Err(CallerUnknown::UnsupportedPlatform)
    }
}

pub fn run_is_alive(run: ProgramRun) -> Result<bool, CallerUnknown> {
    process_run(run.process_id()).map(|current| current == Some(run))
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) struct StartTime {
    pub(crate) seconds: u64,
    pub(crate) microseconds: u64,
}

/// A running program: the name of the file it was started from, also after an update has
/// renamed or removed that file, and the file if it is still there.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AncestorProgram {
    pub process: i32,
    pub name: String,
    pub file: Option<PathBuf>,
    pub is_of_this_user: bool,
}

/// A program and those it stands below, the nearest first.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Ancestry {
    pub programs: Vec<AncestorProgram>,
    /// Whether the last of them was started by the first process of the Mac, or has lost its
    /// parent. False when one above could not be read.
    pub reaches_the_top: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum CallerUnknown {
    #[error("this system is not asked")]
    UnsupportedPlatform,
    #[error("it is not a connection of this Mac with itself")]
    NotLoopback,
    #[error("no program of this user holds the connection")]
    NotHeld,
    #[error("several programs hold the connection")]
    SeveralHolders,
    #[error("the program ended meanwhile")]
    Ended,
    #[error("the kernel signature could not be read")]
    SignatureUnavailable,
}

/// The one program of this user that holds the caller's end of `connection`. Looks through all
/// programs of the user, so it blocks for some milliseconds.
pub fn program_holding(connection: &LoopbackConnection) -> Result<ProgramRun, CallerUnknown> {
    let on_loopback = |address: SocketAddr| address.ip().to_canonical().is_loopback();
    if !on_loopback(connection.caller) || !on_loopback(connection.listener) {
        return Err(CallerUnknown::NotLoopback);
    }
    #[cfg(target_os = "macos")]
    return crate::macos_processes::program_holding(connection);
    #[cfg(not(target_os = "macos"))]
    Err(CallerUnknown::UnsupportedPlatform)
}

/// The program of `run` and those above it.
pub fn ancestry(run: ProgramRun) -> Result<Ancestry, CallerUnknown> {
    #[cfg(target_os = "macos")]
    return crate::macos_processes::ancestry(run);
    #[cfg(not(target_os = "macos"))]
    {
        let _ = run;
        Err(CallerUnknown::UnsupportedPlatform)
    }
}

#[cfg(test)]
#[path = "loopback_caller_test.rs"]
mod tests;
