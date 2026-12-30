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
    pub(crate) async fn browser_login(
        &self,
        home: &crate::ClaudeProfileHome,
    ) -> Result<ClaudeBrowserLogin, Error> {
        let mut command = self.command(
            &home.config_dir,
            &ClaudeLaunchAuth::OAuth,
            &["auth", "login", "--claudeai"],
        )?;
        let child = command
            .env("BROWSER", "/usr/bin/true")
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .spawn()?;
        let group = child
            .id()
            .and_then(|pid| rustix::process::Pid::from_raw(pid.cast_signed()));
        let mut session = ClaudeBrowserLogin {
            child,
            group,
            authorization_uri: String::new(),
        };
        let result = session.read_address().await;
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

    pub(crate) async fn logout(&self, home: &crate::ClaudeProfileHome) -> Result<(), Error> {
        let mut command = self.command(
            &home.config_dir,
            &ClaudeLaunchAuth::OAuth,
            &["auth", "logout"],
        )?;
        let mut child = command
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()?;
        let group = child
            .id()
            .and_then(|pid| rustix::process::Pid::from_raw(pid.cast_signed()));
        let _guard = ClaudeProcessGroup(group);
        tokio::select! {
            result=child.wait()=>if result?.success(){Ok(())}else{Err(Error::CliUnavailable)},
            ()=self.clock.sleep_for(Duration::from_secs(10))=>{
                drop(_guard);
                child.wait().await?;
                Err(Error::CliTimedOut)
            }
        }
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

    fn probe_quota<'a>(
        &'a self,
        config_dir: &'a Path,
        auth: &'a ClaudeLaunchAuth,
    ) -> ClaudeCliFuture<'a, ProfileQuotaHealth> {
        Box::pin(async move {
            let mut child = self
                .command(
                    config_dir,
                    auth,
                    &[
                        "-p",
                        "--input-format",
                        "stream-json",
                        "--output-format",
                        "stream-json",
                        "--verbose",
                    ],
                )?
                .stdin(Stdio::piped())
                .process_group(0)
                .spawn()
                .map_err(|_| Error::CliUnavailable)?;
            let group = ClaudeProcessGroup(
                child
                    .id()
                    .and_then(|pid| rustix::process::Pid::from_raw(pid.cast_signed())),
            );
            let result = router_clock::timeout(
                &*self.clock,
                self.timeout,
                crate::usage_probe::read_usage(
                    &mut child,
                    auth,
                    self.clock.utc_now().timestamp_millis(),
                ),
            )
            .await;
            drop(group);
            child.wait().await?;
            result.map_err(|_| Error::CliTimedOut)?
        })
    }
}

const SIGN_IN_ENDPOINT: &str = "https://claude.ai/oauth/authorize";

pub struct ClaudeBrowserLogin {
    child: tokio::process::Child,
    group: Option<rustix::process::Pid>,
    pub authorization_uri: String,
}

struct ClaudeProcessGroup(Option<rustix::process::Pid>);
impl Drop for ClaudeProcessGroup {
    fn drop(&mut self) {
        if let Some(group) = self.0 {
            let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
        }
    }
}

impl ClaudeBrowserLogin {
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

    pub async fn finish(self, code: &str) -> Result<(), Error> {
        self.finish_until(code, std::future::pending()).await
    }

    pub async fn finish_until(
        mut self,
        code: &str,
        stop: impl Future<Output = ()>,
    ) -> Result<(), Error> {
        use tokio::io::AsyncWriteExt;
        let result = if code.is_empty() || code.chars().any(char::is_control) {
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
impl Drop for ClaudeBrowserLogin {
    fn drop(&mut self) {
        self.stop_group();
    }
}

#[cfg(test)]
#[path = "browser_login_test.rs"]
mod browser_tests;
