//! The injected Claude CLI boundary and its native implementation.
use crate::{
    ClaudeAdapterError as Error, ClaudeAuthStatus, ClaudeLaunchAuth, launch_spec::base_environment,
    parse_claude_auth_status_json,
};
use router_clock::RuntimeClock;
use std::{
    collections::BTreeMap,
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    process::Stdio,
    sync::Arc,
    time::Duration,
};
use switchboard_account_contracts::ProfileQuotaHealth;

pub type ClaudeCliFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, Error>> + Send + 'a>>;

/// Probes share the worker’s isolated directory and single auth method.
pub trait ClaudeCliPort: Send + Sync {
    fn probe_auth_status<'a>(
        &'a self,
        config_dir: &'a Path,
        auth: &'a ClaudeLaunchAuth,
    ) -> ClaudeCliFuture<'a, ClaudeAuthStatus>;
    fn probe_quota<'a>(
        &'a self,
        config_dir: &'a Path,
        auth: &'a ClaudeLaunchAuth,
    ) -> ClaudeCliFuture<'a, ProfileQuotaHealth>;
}

/// Runs the installed Claude CLI with the environment captured by the Host.
pub struct NativeClaudeCli {
    executable: PathBuf,
    clock: Arc<dyn RuntimeClock>,
    timeout: Duration,
    environment: BTreeMap<String, String>,
}

impl NativeClaudeCli {
    pub fn new(
        executable: PathBuf,
        clock: Arc<dyn RuntimeClock>,
        timeout: Duration,
        ambient: Vec<(String, String)>,
    ) -> Self {
        Self {
            executable,
            clock,
            timeout,
            environment: base_environment(&ambient, &[]),
        }
    }

    fn command(
        &self,
        config_dir: &Path,
        auth: &ClaudeLaunchAuth,
        arguments: &[&str],
    ) -> Result<tokio::process::Command, Error> {
        let mut command = tokio::process::Command::new(&self.executable);
        command
            .args(arguments)
            .env_clear()
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        command.envs(&self.environment);
        for (name, value) in auth.profile_environment(config_dir)? {
            command.env(name, value.as_str());
        }
        Ok(command)
    }

    async fn run(
        &self,
        config_dir: &Path,
        auth: &ClaudeLaunchAuth,
        arguments: &[&str],
    ) -> Result<Vec<u8>, Error> {
        let child = self
            .command(config_dir, auth, arguments)?
            .spawn()
            .map_err(|_| Error::CliUnavailable)?;
        // Dropping the future on timeout drops the child, which kills it.
        let output = router_clock::timeout(&*self.clock, self.timeout, child.wait_with_output())
            .await
            .map_err(|_| Error::CliTimedOut)?
            .map_err(|_| Error::CliUnavailable)?;
        if output.stdout.is_empty() {
            return Err(Error::CliUnavailable);
        }
        Ok(output.stdout)
    }
}

impl ClaudeCliPort for NativeClaudeCli {
    fn probe_auth_status<'a>(
        &'a self,
        config_dir: &'a Path,
        auth: &'a ClaudeLaunchAuth,
    ) -> ClaudeCliFuture<'a, ClaudeAuthStatus> {
        Box::pin(async move {
            let stdout = self
                .run(config_dir, auth, &["auth", "status", "--json"])
                .await?;
            parse_claude_auth_status_json(&stdout)
        })
    }

    /// The CLI has no usage read. Until a rate-limit refusal is observed at runtime the
    /// profile reports no limit reached and no windows, which is the truthful state.
    fn probe_quota<'a>(
        &'a self,
        _config_dir: &'a Path,
        _auth: &'a ClaudeLaunchAuth,
    ) -> ClaudeCliFuture<'a, ProfileQuotaHealth> {
        Box::pin(async move {
            Ok(ProfileQuotaHealth {
                observed_at_ms: self.clock.utc_now().timestamp_millis(),
                ..ProfileQuotaHealth::default()
            })
        })
    }
}
