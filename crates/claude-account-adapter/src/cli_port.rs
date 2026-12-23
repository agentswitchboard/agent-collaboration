//! The injected Claude CLI boundary and its native implementation.
use crate::{
    ClaudeAdapterError as Error, ClaudeAuthStatus, launch_spec::CLAUDE_CONFIG_DIR_ENV,
    launch_spec::LAUNCH_ENV_ALLOWLIST, launch_spec::STRIPPED_LAUNCH_ENV,
    parse_claude_auth_status_json,
};
use router_clock::RuntimeClock;
use std::{
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    process::Stdio,
    sync::Arc,
    time::Duration,
};
use switchboard_account_contracts::{ProfileQuotaHealth, ProjectionReport};
use zeroize::Zeroizing;

pub type ClaudeCliFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, Error>> + Send + 'a>>;

/// Every call names the isolated directory. `extra_env` carries only profile
/// credentials (a sealed setup token or a commercial lease), never ambient values.
pub trait ClaudeCliPort: Send + Sync {
    fn probe_auth_status<'a>(
        &'a self,
        config_dir: &'a Path,
        extra_env: &'a [(String, Zeroizing<String>)],
    ) -> ClaudeCliFuture<'a, ClaudeAuthStatus>;
    fn probe_quota<'a>(
        &'a self,
        config_dir: &'a Path,
        extra_env: &'a [(String, Zeroizing<String>)],
    ) -> ClaudeCliFuture<'a, ProfileQuotaHealth>;
    fn project_extensions<'a>(
        &'a self,
        config_dir: &'a Path,
        revision: u64,
        digest: &'a str,
    ) -> ClaudeCliFuture<'a, ProjectionReport>;
}

/// Runs the installed `claude` with a cleared environment: the allowlisted ambient
/// values the Host captured, the isolated directory and the profile's credentials.
pub struct NativeClaudeCli {
    executable: PathBuf,
    clock: Arc<dyn RuntimeClock>,
    timeout: Duration,
    ambient: Vec<(String, String)>,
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
            ambient: crate::filter_launch_allowlist(ambient),
        }
    }

    fn command(
        &self,
        config_dir: &Path,
        extra_env: &[(String, Zeroizing<String>)],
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
        for (name, value) in &self.ambient {
            if LAUNCH_ENV_ALLOWLIST.contains(&name.as_str())
                && !STRIPPED_LAUNCH_ENV.contains(&name.as_str())
            {
                command.env(name, value);
            }
        }
        for (name, value) in extra_env {
            crate::launch_spec::validate_variable_name(name)?;
            if name == CLAUDE_CONFIG_DIR_ENV {
                return Err(Error::InvalidLeaseVariable);
            }
            command.env(name, value.as_str());
        }
        command.env(CLAUDE_CONFIG_DIR_ENV, config_dir);
        Ok(command)
    }

    async fn run(
        &self,
        config_dir: &Path,
        extra_env: &[(String, Zeroizing<String>)],
        arguments: &[&str],
    ) -> Result<Vec<u8>, Error> {
        let child = self
            .command(config_dir, extra_env, arguments)?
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
        extra_env: &'a [(String, Zeroizing<String>)],
    ) -> ClaudeCliFuture<'a, ClaudeAuthStatus> {
        Box::pin(async move {
            let stdout = self
                .run(config_dir, extra_env, &["auth", "status", "--json"])
                .await?;
            parse_claude_auth_status_json(&stdout)
        })
    }

    /// The CLI has no usage read. Until a rate-limit refusal is observed at runtime the
    /// profile reports no limit reached and no windows, which is the truthful state.
    fn probe_quota<'a>(
        &'a self,
        _config_dir: &'a Path,
        _extra_env: &'a [(String, Zeroizing<String>)],
    ) -> ClaudeCliFuture<'a, ProfileQuotaHealth> {
        Box::pin(async move {
            Ok(ProfileQuotaHealth {
                observed_at_ms: self.clock.utc_now().timestamp_millis(),
                ..ProfileQuotaHealth::default()
            })
        })
    }

    fn project_extensions<'a>(
        &'a self,
        _config_dir: &'a Path,
        _revision: u64,
        _digest: &'a str,
    ) -> ClaudeCliFuture<'a, ProjectionReport> {
        Box::pin(std::future::ready(Err(Error::ProjectionUnsupported)))
    }
}
