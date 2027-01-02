//! Safe retained Tokio child and exact Unix process-group signal primitives.

use codex_native_integration::{is_rex_env_key, strip_rex_env_std, strip_rex_env_tokio};
use rustix::process::{Pid, Signal};
use std::ffi::{OsStr, OsString};
use std::path::PathBuf;
use std::process::{ExitStatus, Stdio};
use thiserror::Error;
use tokio::process::{Child, Command};

/// Child stdout/stderr behavior selected by the composition root.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChildOutput {
    /// Preserve the foreground process's output streams.
    Inherit,
    /// Discard fixture or explicitly quiet child output.
    Null,
    /// Capture stderr for producer-side classification and discard stdout.
    Telemetry,
}

/// Cloneable exact child command projection for restart/recovery.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChildCommandSpec {
    executable: PathBuf,
    arguments: Vec<OsString>,
    environment: Vec<(OsString, OsString)>,
    output: ChildOutput,
}

impl ChildCommandSpec {
    /// Creates an exact executable projection without PATH re-resolution.
    #[must_use]
    pub fn new(executable: PathBuf) -> Self {
        Self {
            executable,
            arguments: Vec::new(),
            environment: Vec::new(),
            output: ChildOutput::Inherit,
        }
    }

    /// Replaces the complete child argument vector.
    #[must_use]
    pub fn with_arguments<TArguments, TArgument>(mut self, arguments: TArguments) -> Self
    where
        TArguments: IntoIterator<Item = TArgument>,
        TArgument: Into<OsString>,
    {
        self.arguments = arguments.into_iter().map(Into::into).collect();
        self
    }

    /// Replaces only the executable while preserving the owner-captured projection.
    #[must_use]
    pub(crate) fn with_executable(mut self, executable: PathBuf) -> Self {
        self.executable = executable;
        self
    }

    #[must_use]
    pub(crate) fn executable(&self) -> &std::path::Path {
        &self.executable
    }

    /// Adds one explicit environment value required by the child projection.
    #[must_use]
    pub fn with_environment<TKey, TValue>(mut self, key: TKey, value: TValue) -> Self
    where
        TKey: Into<OsString>,
        TValue: AsRef<OsStr>,
    {
        self.environment
            .push((key.into(), value.as_ref().to_os_string()));
        self
    }

    /// Selects inherited or discarded child output.
    #[must_use]
    pub const fn with_output(mut self, output: ChildOutput) -> Self {
        self.output = output;
        self
    }

    pub(crate) fn command(&self) -> Command {
        self.command_for_executable(&self.executable)
    }

    /// Retains argv/environment/output while pinning an owner-captured executable.
    pub(crate) fn command_for_executable(&self, executable: &std::path::Path) -> Command {
        let mut command = Command::from(self.std_command_for_executable(executable));
        if self.output == ChildOutput::Telemetry {
            command.stderr(Stdio::piped());
        }
        command
    }

    pub(crate) fn std_command(&self) -> std::process::Command {
        self.std_command_for_executable(&self.executable)
    }

    fn std_command_for_executable(&self, executable: &std::path::Path) -> std::process::Command {
        let mut command = std::process::Command::new(executable);
        strip_rex_env_std(&mut command);
        let env = self.environment.iter().filter(|(k, _)| !is_rex_env_key(k));
        command.args(&self.arguments).envs(env.map(|(k, v)| (k, v)));
        if self.output != ChildOutput::Inherit {
            command.stdout(Stdio::null()).stderr(Stdio::null());
        }
        command
    }

    pub(crate) fn captures_stderr_telemetry(&self) -> bool {
        self.output == ChildOutput::Telemetry
    }
}

#[cfg(feature = "test-support")]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChildProcessObservation {
    SignalledPid { pid: u32, signal: Signal },
    SignalledGroup { group: u32, signal: Signal },
    Reaped { pid: u32 },
}

/// Retained child started in a process group isolated from the foreground host.
pub struct ProcessGroupChild {
    child: Child,
    process_id: Pid,
    process_group_id: Pid,
    #[cfg(feature = "test-support")]
    observations: Option<tokio::sync::mpsc::UnboundedSender<ChildProcessObservation>>,
}

impl ProcessGroupChild {
    /// Spawns one child as the leader of its own process group.
    pub fn spawn(command: &mut Command) -> Result<Self, ProcessGroupError> {
        Self::spawn_inner(command, None)
    }

    pub(crate) fn spawn_with_stderr_telemetry(
        command: &mut Command,
        source: &'static str,
    ) -> Result<Self, ProcessGroupError> {
        Self::spawn_inner(command, Some(source))
    }

    fn spawn_inner(
        command: &mut Command,
        diagnostic_source: Option<&'static str>,
    ) -> Result<Self, ProcessGroupError> {
        command.env_remove(crate::inherited_lock_environment());
        strip_rex_env_tokio(command);
        command.process_group(0);
        let mut child = command.spawn().map_err(ProcessGroupError::Spawn)?;
        if let (Some(source), Some(stderr)) = (diagnostic_source, child.stderr.take()) {
            crate::child_diagnostics::spawn_child_stderr_reader(source, stderr);
        }
        let raw_process_id = child.id().ok_or(ProcessGroupError::MissingProcessId)?;
        let signed_process_id = i32::try_from(raw_process_id)
            .map_err(|_error| ProcessGroupError::InvalidProcessId(raw_process_id))?;
        let process_id = Pid::from_raw(signed_process_id)
            .ok_or(ProcessGroupError::InvalidProcessId(raw_process_id))?;
        Ok(Self {
            child,
            process_id,
            process_group_id: process_id,
            #[cfg(feature = "test-support")]
            observations: None,
        })
    }

    /// Returns the exact retained child PID.
    #[must_use]
    pub fn process_id(&self) -> u32 {
        self.process_id.as_raw_nonzero().get().unsigned_abs()
    }

    /// Returns the isolated child process-group ID.
    #[must_use]
    pub fn process_group_id(&self) -> u32 {
        self.process_group_id.as_raw_nonzero().get().unsigned_abs()
    }

    /// Sends SIGTERM to the exact retained child PID.
    pub fn send_terminate(&self) -> Result<(), ProcessGroupError> {
        rustix::process::kill_process(self.process_id, Signal::TERM)
            .map_err(ProcessGroupError::Signal)?;
        #[cfg(feature = "test-support")]
        self.observe(ChildProcessObservation::SignalledPid {
            pid: self.process_id(),
            signal: Signal::TERM,
        });
        Ok(())
    }

    /// Sends SIGTERM to the complete isolated child process group.
    pub fn send_group_terminate(&self) -> Result<(), ProcessGroupError> {
        rustix::process::kill_process_group(self.process_group_id, Signal::TERM)
            .map_err(ProcessGroupError::Signal)?;
        #[cfg(feature = "test-support")]
        self.observe(ChildProcessObservation::SignalledGroup {
            group: self.process_group_id(),
            signal: Signal::TERM,
        });
        Ok(())
    }

    /// Sends SIGKILL to the complete isolated child process group.
    pub fn send_group_kill(&self) -> Result<(), ProcessGroupError> {
        rustix::process::kill_process_group(self.process_group_id, Signal::KILL)
            .map_err(ProcessGroupError::Signal)?;
        #[cfg(feature = "test-support")]
        self.observe(ChildProcessObservation::SignalledGroup {
            group: self.process_group_id(),
            signal: Signal::KILL,
        });
        Ok(())
    }

    /// Observes and reaps an already-exited child without waiting.
    pub fn try_wait(&mut self) -> Result<Option<ExitStatus>, ProcessGroupError> {
        self.child.try_wait().map_err(ProcessGroupError::Wait)
    }

    /// Asynchronously waits for and reaps the retained child.
    pub async fn wait(&mut self) -> Result<ExitStatus, ProcessGroupError> {
        let exit = self.child.wait().await.map_err(ProcessGroupError::Wait)?;
        #[cfg(feature = "test-support")]
        self.observe(ChildProcessObservation::Reaped {
            pid: self.process_id(),
        });
        Ok(exit)
    }

    #[cfg(feature = "test-support")]
    pub fn observe_process_for_test(
        &mut self,
    ) -> tokio::sync::mpsc::UnboundedReceiver<ChildProcessObservation> {
        let (send, receive) = tokio::sync::mpsc::unbounded_channel();
        self.observations = Some(send);
        receive
    }

    #[cfg(feature = "test-support")]
    fn observe(&self, observation: ChildProcessObservation) {
        if let Some(observations) = &self.observations {
            let _observer_gone = observations.send(observation);
        }
    }

    #[cfg(feature = "test-support")]
    pub fn kill_fixture_for_test(&mut self) -> std::io::Result<()> {
        self.child.start_kill()
    }
}

/// Process spawn, signal, or wait failure for an exactly retained child.
#[derive(Debug, Error)]
pub enum ProcessGroupError {
    /// Tokio failed to spawn the child.
    #[error("failed spawning isolated child process: {0}")]
    Spawn(#[source] std::io::Error),
    /// Spawned child did not expose a process identifier.
    #[error("spawned child did not expose a process identifier")]
    MissingProcessId,
    /// Child PID could not be represented by the platform signal API.
    #[error("spawned child process identifier is invalid: {0}")]
    InvalidProcessId(u32),
    /// Exact-PID signal failed.
    #[error("failed signalling retained child: {0}")]
    Signal(#[source] rustix::io::Errno),
    /// Async child observation or reap failed.
    #[error("failed waiting for retained child: {0}")]
    Wait(#[source] std::io::Error),
}

#[cfg(test)]
#[path = "process_group_child_test.rs"]
mod tests;
