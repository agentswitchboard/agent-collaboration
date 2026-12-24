//! The injected `agy` CLI boundary and its native implementation.
use crate::{
    AntigravityAdapterError as Error, AntigravityClock,
    clock::within,
    launch_spec::{
        AGY_FORCE_FILE_TOKEN_STORAGE_ENV, HOME_ENV, LAUNCH_ENV_ALLOWLIST, is_stripped_variable,
        validate_credentials,
    },
    parse_agy_login_status, parse_agy_usage_json,
};
use std::{
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    process::{Output, Stdio},
    sync::Arc,
    time::Duration,
};
use switchboard_account_contracts::{ProfileQuotaHealth, ProjectionReport};
use zeroize::Zeroizing;

pub type AntigravityCliFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, Error>> + Send + 'a>>;

/// Every call names the isolated home. `extra_env` carries only profile credentials (a
/// sealed Gemini API key or a commercial lease), never ambient values.
pub trait AntigravityCliPort: Send + Sync {
    /// `Ok(Some(id))` when signed in through Google OAuth, `Ok(None)` when signed out.
    fn probe_auth_status<'a>(
        &'a self,
        profile_home: &'a Path,
        extra_env: &'a [(String, Zeroizing<String>)],
    ) -> AntigravityCliFuture<'a, Option<String>>;
    fn probe_quota<'a>(
        &'a self,
        profile_home: &'a Path,
        extra_env: &'a [(String, Zeroizing<String>)],
        observed_at_ms: i64,
    ) -> AntigravityCliFuture<'a, ProfileQuotaHealth>;
    fn project_extensions<'a>(
        &'a self,
        profile_home: &'a Path,
        revision: u64,
        digest: &'a str,
    ) -> AntigravityCliFuture<'a, ProjectionReport>;
}

/// Runs the installed `agy` with a cleared environment: the allowlisted ambient values
/// the Host captured, the profile's credentials, then the pinned home and file token storage.
pub struct NativeAntigravityCli {
    executable: std::sync::OnceLock<PathBuf>,
    clock: Arc<dyn AntigravityClock>,
    timeout: Duration,
    ambient: Vec<(String, String)>,
}

/// The CLI exits 1 with this text on stderr when the profile is signed out.
const SIGNED_OUT_EXIT: i32 = 1;

impl NativeAntigravityCli {
    pub fn new(
        executable: PathBuf,
        clock: Arc<dyn AntigravityClock>,
        timeout: Duration,
        ambient: Vec<(String, String)>,
    ) -> Self {
        Self {
            executable: std::sync::OnceLock::from(executable),
            ..Self::pending_provider_startup(clock, timeout, ambient)
        }
    }

    /// Host account composition precedes provider discovery. Probes fail closed until binding.
    pub fn pending_provider_startup(
        clock: Arc<dyn AntigravityClock>,
        timeout: Duration,
        ambient: Vec<(String, String)>,
    ) -> Self {
        Self {
            executable: std::sync::OnceLock::new(),
            clock,
            timeout,
            ambient: crate::filter_launch_allowlist(ambient),
        }
    }

    pub(crate) fn bind_executable(&self, path: PathBuf) -> Result<(), Error> {
        if !path.is_absolute() {
            return Err(Error::CliUnavailable);
        }
        match self.executable.set(path) {
            Ok(()) => Ok(()),
            Err(requested) if self.executable.get() == Some(&requested) => Ok(()),
            Err(_) => Err(Error::CliUnavailable),
        }
    }

    fn command(
        &self,
        profile_home: &Path,
        extra_env: &[(String, Zeroizing<String>)],
        arguments: &[&str],
    ) -> Result<tokio::process::Command, Error> {
        if !profile_home.is_absolute() {
            return Err(Error::InvalidProfileDirectory {
                reason: "profile home must be absolute",
            });
        }
        let mut command =
            tokio::process::Command::new(self.executable.get().ok_or(Error::CliUnavailable)?);
        command
            .args(arguments)
            .env_clear()
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        for (name, value) in &self.ambient {
            if LAUNCH_ENV_ALLOWLIST.contains(&name.as_str()) && !is_stripped_variable(name) {
                command.env(name, value);
            }
        }
        validate_credentials(extra_env)?;
        for (name, value) in extra_env {
            command.env(name, value.as_str());
        }
        command
            .env(HOME_ENV, profile_home)
            .env(AGY_FORCE_FILE_TOKEN_STORAGE_ENV, "1");
        Ok(command)
    }

    async fn run(
        &self,
        profile_home: &Path,
        extra_env: &[(String, Zeroizing<String>)],
        arguments: &[&str],
    ) -> Result<Output, Error> {
        let child = self
            .command(profile_home, extra_env, arguments)?
            .spawn()
            .map_err(|_| Error::CliUnavailable)?;
        // Dropping the future on timeout drops the child, which kills it.
        within(&*self.clock, self.timeout, child.wait_with_output())
            .await
            .ok_or(Error::CliTimedOut)?
            .map_err(|_| Error::CliUnavailable)
    }
}

/// Exit 0 must carry a recognised status line; exit 1 is accepted only with the exact
/// signed-out line. Any other exit, or a crash message on exit 1, fails closed.
fn login_status(output: &Output) -> Result<Option<String>, Error> {
    let text = if output.stdout.is_empty() {
        &output.stderr
    } else {
        &output.stdout
    };
    let text = std::str::from_utf8(text).map_err(|_| Error::InvalidProbeOutput {
        reason: "login status is not UTF-8",
    })?;
    match output.status.code() {
        Some(0) => parse_agy_login_status(text),
        Some(SIGNED_OUT_EXIT) => match parse_agy_login_status(text)? {
            None => Ok(None),
            Some(_) => Err(Error::InvalidProbeOutput {
                reason: "a failed status probe reported a principal",
            }),
        },
        Some(_) | None => Err(Error::CliUnavailable),
    }
}

impl AntigravityCliPort for NativeAntigravityCli {
    fn probe_auth_status<'a>(
        &'a self,
        profile_home: &'a Path,
        extra_env: &'a [(String, Zeroizing<String>)],
    ) -> AntigravityCliFuture<'a, Option<String>> {
        Box::pin(async move {
            let output = self
                .run(profile_home, extra_env, &["login", "--status"])
                .await?;
            login_status(&output)
        })
    }

    fn probe_quota<'a>(
        &'a self,
        profile_home: &'a Path,
        extra_env: &'a [(String, Zeroizing<String>)],
        observed_at_ms: i64,
    ) -> AntigravityCliFuture<'a, ProfileQuotaHealth> {
        Box::pin(async move {
            let output = self
                .run(profile_home, extra_env, &["usage", "--json"])
                .await?;
            if !output.status.success() || output.stdout.is_empty() {
                return Err(Error::CliUnavailable);
            }
            parse_agy_usage_json(&output.stdout, observed_at_ms)
        })
    }

    /// `agy plugin` and `agy mcp` projection is not wired yet; the truthful answer is unsupported.
    fn project_extensions<'a>(
        &'a self,
        _profile_home: &'a Path,
        _revision: u64,
        _digest: &'a str,
    ) -> AntigravityCliFuture<'a, ProjectionReport> {
        Box::pin(std::future::ready(Err(Error::ProjectionUnsupported)))
    }
}

#[cfg(test)]
#[path = "cli_port_test.rs"]
mod tests;
