//! The injected `agy` CLI boundary and its native implementation.
use crate::{
    AntigravityAdapterError as Error, AntigravityClock,
    clock::within,
    launch_spec::{AGY_FORCE_FILE_TOKEN_STORAGE_ENV, GEMINI_API_KEY_ENV, provider_environment},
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
use switchboard_account_contracts::ProfileQuotaHealth;
use switchboard_credential_custody::HarnessToken;

pub type AntigravityCliFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, Error>> + Send + 'a>>;

/// Non-interactive probes use only the private probe home prepared under the profile lock.
pub trait AntigravityCliPort: Send + Sync {
    /// `Ok(Some(id))` when signed in through Google OAuth, `Ok(None)` when signed out.
    fn probe_auth_status<'a>(
        &'a self,
        probe_home: &'a Path,
        api_key: Option<&'a HarnessToken>,
    ) -> AntigravityCliFuture<'a, Option<String>>;
    fn probe_quota<'a>(
        &'a self,
        probe_home: &'a Path,
        api_key: Option<&'a HarnessToken>,
        observed_at_ms: i64,
    ) -> AntigravityCliFuture<'a, ProfileQuotaHealth>;
}

pub struct NativeAntigravityCli {
    executable: std::sync::OnceLock<PathBuf>,
    clock: Arc<dyn AntigravityClock>,
    timeout: Duration,
    ambient: zeroize::Zeroizing<Vec<(String, String)>>,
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
            ambient: zeroize::Zeroizing::new(provider_environment(ambient).into_iter().collect()),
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
        probe_home: &Path,
        api_key: Option<&HarnessToken>,
        arguments: &[&str],
    ) -> Result<tokio::process::Command, Error> {
        if !probe_home.is_absolute() {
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
        for (name, value) in self.ambient.iter() {
            command.env(name, value);
        }
        command
            .env("HOME", probe_home)
            .env(AGY_FORCE_FILE_TOKEN_STORAGE_ENV, "1");
        if let Some(key) = api_key {
            command.env(GEMINI_API_KEY_ENV, key.expose_secret());
        }
        Ok(command)
    }

    async fn run(
        &self,
        probe_home: &Path,
        api_key: Option<&HarnessToken>,
        arguments: &[&str],
    ) -> Result<Output, Error> {
        let child = self
            .command(probe_home, api_key, arguments)?
            .spawn()
            .map_err(|_| Error::CliUnavailable)?;
        // Dropping the future on timeout drops the child, which kills it.
        within(&*self.clock, self.timeout, child.wait_with_output())
            .await
            .ok_or(Error::CliTimedOut)?
            .map_err(|_| Error::CliUnavailable)
    }
    pub(crate) async fn browser_login(
        &self,
        home: &crate::AntigravityProfileHome,
    ) -> Result<AntigravityBrowserLogin, Error> {
        let mut command = self.command(&home.probe_home(), None, &["login", "--no-browser"])?;
        let child = command
            .env("BROWSER", "/usr/bin/true")
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .spawn()?;
        let group = child
            .id()
            .and_then(|pid| rustix::process::Pid::from_raw(pid.cast_signed()));
        let mut session = AntigravityBrowserLogin {
            child,
            group,
            clock: self.clock.clone(),
            authorization_uri: String::new(),
        };
        let result = tokio::select! {
            result=session.read_address()=>result,
            ()=self.clock.sleep_for(Duration::from_secs(20))=>Err(Error::CliTimedOut)
        };
        match result {
            Ok(uri) => {
                session.authorization_uri = uri;
                Ok(session)
            }
            Err(error) => {
                session.cancel().await?;
                Err(error)
            }
        }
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
        probe_home: &'a Path,
        api_key: Option<&'a HarnessToken>,
    ) -> AntigravityCliFuture<'a, Option<String>> {
        Box::pin(async move {
            let output = self
                .run(probe_home, api_key, &["login", "--status"])
                .await?;
            login_status(&output)
        })
    }

    fn probe_quota<'a>(
        &'a self,
        probe_home: &'a Path,
        api_key: Option<&'a HarnessToken>,
        observed_at_ms: i64,
    ) -> AntigravityCliFuture<'a, ProfileQuotaHealth> {
        Box::pin(async move {
            let output = self.run(probe_home, api_key, &["usage", "--json"]).await?;
            if !output.status.success() || output.stdout.is_empty() {
                return Err(Error::CliUnavailable);
            }
            parse_agy_usage_json(&output.stdout, observed_at_ms)
        })
    }
}

const SIGN_IN_ENDPOINT: &str = "https://accounts.google.com/o/oauth2/auth";

pub struct AntigravityBrowserLogin {
    child: tokio::process::Child,
    group: Option<rustix::process::Pid>,
    clock: Arc<dyn AntigravityClock>,
    pub authorization_uri: String,
}

impl AntigravityBrowserLogin {
    async fn read_address(&mut self) -> Result<String, Error> {
        use switchboard_account_contracts::BrowserLoginOutput;
        use tokio::io::AsyncReadExt;
        // Child::wait closes stdin even when another select branch wins.
        let stdin = self.child.stdin.take().ok_or(Error::CliUnavailable)?;
        let mut stdout = self.child.stdout.take().ok_or(Error::CliUnavailable)?;
        let mut stderr = self.child.stderr.take().ok_or(Error::CliUnavailable)?;
        let (mut out, mut err) = (BrowserLoginOutput::default(), BrowserLoginOutput::default());
        let (mut open_out, mut open_err) = (true, true);
        let mut remaining = 65536usize;
        while remaining > 0 && (open_out || open_err) {
            let mut a = [0; 1024];
            let mut b = [0; 1024];
            let size = remaining.min(1024);
            let (bytes, parser) = tokio::select! {
                biased;
                _=self.child.wait()=>return Err(Error::CliUnavailable),
                n=stdout.read(a.get_mut(..size).ok_or(Error::CliUnavailable)?),if open_out=>{
                    let n=n?;open_out=n!=0;(a.get(..n).ok_or(Error::CliUnavailable)?,&mut out)
                }
                n=stderr.read(b.get_mut(..size).ok_or(Error::CliUnavailable)?),if open_err=>{
                    let n=n?;open_err=n!=0;(b.get(..n).ok_or(Error::CliUnavailable)?,&mut err)
                }
            };
            remaining -= bytes.len();
            if let Some(uri) = parser.push(bytes, SIGN_IN_ENDPOINT) {
                self.child.stdin = Some(stdin);
                self.child.stdout = Some(stdout);
                self.child.stderr = Some(stderr);
                return Ok(uri);
            }
        }
        Err(Error::CliUnavailable)
    }

    pub async fn finish(self, code: &str, remaining: Duration) -> Result<(), Error> {
        self.finish_until(code, remaining, std::future::pending())
            .await
    }

    pub async fn finish_until(
        mut self,
        code: &str,
        remaining: Duration,
        stop: impl Future<Output = ()>,
    ) -> Result<(), Error> {
        use tokio::io::AsyncWriteExt;
        let result = if code.is_empty() || code.chars().any(char::is_control) || remaining.is_zero()
        {
            Err(Error::CliUnavailable)
        } else {
            let work = async {
                let mut input = self.child.stdin.take().ok_or(Error::CliUnavailable)?;
                input.write_all(code.as_bytes()).await?;
                input.write_all(b"\n").await?;
                drop(input);
                let mut out = self.child.stdout.take().ok_or(Error::CliUnavailable)?;
                let mut err = self.child.stderr.take().ok_or(Error::CliUnavailable)?;
                let mut sink_a = tokio::io::sink();
                let mut sink_b = tokio::io::sink();
                let drain = async {
                    let _ = tokio::join!(
                        tokio::io::copy(&mut out, &mut sink_a),
                        tokio::io::copy(&mut err, &mut sink_b)
                    );
                    std::future::pending::<()>().await
                };
                tokio::select! {
                    result=self.child.wait()=>if result?.success(){Ok(())}else{Err(Error::CliUnavailable)},
                    ()=drain=>Err(Error::CliUnavailable),
                }
            };
            tokio::select! {
                ()=stop=>Err(Error::CliUnavailable),
                result=work=>result,
                ()=self.clock.sleep_for(remaining.min(Duration::from_secs(60)))=>Err(Error::CliTimedOut)
            }
        };
        self.cancel().await?;
        result
    }

    fn stop_group(&mut self) {
        if let Some(group) = self.group.take() {
            let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
        }
    }

    pub async fn cancel(mut self) -> Result<(), Error> {
        self.stop_group();
        self.child.wait().await?;
        Ok(())
    }
}
impl Drop for AntigravityBrowserLogin {
    fn drop(&mut self) {
        self.stop_group();
    }
}

#[cfg(test)]
#[path = "cli_port_test.rs"]
mod tests;

#[cfg(test)]
#[path = "browser_login_test.rs"]
mod browser_tests;
