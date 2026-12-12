//! Native AGY subprocess boundary. Authentication and usage output stay private.
use acp_client_runtime::{ExternalProviderLaunch, LaunchEnvPolicy, ProviderPersistenceTarget};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use std::{
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    process::{Command, Stdio},
};

#[derive(Debug, Clone, Copy, thiserror::Error)]
#[error("Antigravity status or usage unavailable")]
pub struct ProbeUnavailable;

pub type Probe<'a, T> = Pin<Box<dyn Future<Output = Result<T, ProbeUnavailable>> + Send + 'a>>;
pub trait AntigravityCliPort: Send + Sync {
    fn status<'a>(&'a self, home: &'a Path) -> Probe<'a, Option<String>>;
    fn usage<'a>(&'a self, home: &'a Path) -> Probe<'a, Usage>;
}

#[derive(Debug, Deserialize)]
pub struct UsageBucket {
    pub id: String,
    pub window: String,
    pub remaining_fraction: f64,
    pub reset_time: Option<DateTime<Utc>>,
    #[serde(default)]
    pub disabled: bool,
}
pub struct Usage {
    pub gemini: Option<Vec<UsageBucket>>,
    pub third_party: Option<Vec<UsageBucket>>,
}

fn parse_status(text: &str) -> Result<Option<String>, ProbeUnavailable> {
    match text.trim() {
        "Error: not signed in" | "not signed in" => Ok(None),
        line => {
            let line = line.strip_suffix('.').unwrap_or(line);
            line.strip_prefix("Signed in as ")
                .and_then(|v| v.strip_suffix(" (Google OAuth)"))
                .filter(|id| !id.is_empty() && !id.chars().any(char::is_whitespace))
                .map(|id| Some(id.to_owned()))
                .ok_or(ProbeUnavailable)
        }
    }
}

fn parse_usage(bytes: &[u8]) -> Result<Usage, ProbeUnavailable> {
    #[derive(Deserialize)]
    struct Group {
        buckets: Vec<serde_json::Value>,
    }
    #[derive(Deserialize)]
    struct UsageData {
        groups: Vec<Group>,
    }
    #[derive(Deserialize)]
    struct UsageCommand {
        name: String,
        data: UsageData,
    }
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Report {
        Envelope {
            status: String,
            command: UsageCommand,
        },
        Named {
            groups: Vec<Group>,
        },
        Groups(Vec<Group>),
    }
    let groups = match serde_json::from_slice(bytes).map_err(|_| ProbeUnavailable)? {
        Report::Envelope { status, command } => {
            if status != "SUCCESS" || command.name != "usage" {
                return Err(ProbeUnavailable);
            }
            command.data.groups
        }
        Report::Named { groups } | Report::Groups(groups) => groups,
    };
    let mut usage = Usage {
        gemini: None,
        third_party: None,
    };
    for raw in groups.into_iter().flat_map(|g| g.buckets) {
        let bucket: UsageBucket = serde_json::from_value(raw).map_err(|_| ProbeUnavailable)?;
        let family = if bucket.id.starts_with("gemini-") {
            &mut usage.gemini
        } else if bucket.id.starts_with("3p-") {
            &mut usage.third_party
        } else {
            continue;
        };
        if bucket.window.is_empty() || !(0.0..=1.0).contains(&bucket.remaining_fraction) {
            return Err(ProbeUnavailable);
        }
        family.get_or_insert_with(Vec::new).push(bucket);
    }
    Ok(usage)
}

#[derive(Clone)]
pub struct NativeAntigravityCli {
    pub executable: PathBuf,
}
fn profile_environment(home: &Path) -> Result<Vec<(String, String)>, ProbeUnavailable> {
    if !home.is_absolute() {
        return Err(ProbeUnavailable);
    }
    let mut env = vec![
        (
            "HOME".into(),
            home.to_str().ok_or(ProbeUnavailable)?.to_owned(),
        ),
        ("AGY_CLI_FORCE_FILE_TOKEN_STORAGE".into(), "1".into()),
    ];
    for key in ["PATH", "LANG", "LC_ALL", "TERM", "TMPDIR"] {
        if let Ok(value) = std::env::var(key) {
            env.push((key.into(), value));
        }
    }
    Ok(env)
}
impl NativeAntigravityCli {
    pub fn launch(&self, home: &Path) -> Result<ExternalProviderLaunch, ProbeUnavailable> {
        let log = home.join("acp.log");
        Ok(ExternalProviderLaunch {
            executable: self.executable.clone(),
            env_policy: LaunchEnvPolicy::ClearAndAllowlist,
            arguments: vec![
                "acp".into(),
                "--gemini-dir".into(),
                ".gemini".into(),
                "--app-data-dir".into(),
                "antigravity-cli".into(),
                "--disable-telemetry".into(),
                "--log-file".into(),
                log.to_str().ok_or(ProbeUnavailable)?.into(),
            ],
            environment: profile_environment(home)?,
            persistence_target: ProviderPersistenceTarget::Unspecified,
        })
    }
    pub fn login(&self, home: &Path) -> Result<Command, ProbeUnavailable> {
        let mut command = self.command(home)?;
        command.arg("login");
        Ok(command)
    }
    fn command(&self, home: &Path) -> Result<Command, ProbeUnavailable> {
        let mut command = Command::new(&self.executable);
        command.env_clear().envs(profile_environment(home)?);
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        Ok(command)
    }
    async fn probe(
        &self,
        home: &Path,
        arguments: [&str; 2],
    ) -> Result<std::process::Output, ProbeUnavailable> {
        tokio::process::Command::from(self.command(home)?)
            .args(arguments)
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output()
            .await
            .map_err(|_| ProbeUnavailable)
    }
}
impl AntigravityCliPort for NativeAntigravityCli {
    fn status<'a>(&'a self, home: &'a Path) -> Probe<'a, Option<String>> {
        Box::pin(async move {
            let output = self.probe(home, ["login", "--status"]).await?;
            if output.status.code() == Some(1) {
                return Ok(None);
            }
            if !output.status.success() {
                return Err(ProbeUnavailable);
            }
            let bytes = if output.stdout.is_empty() {
                &output.stderr
            } else {
                &output.stdout
            };
            parse_status(std::str::from_utf8(bytes).map_err(|_| ProbeUnavailable)?)
        })
    }
    fn usage<'a>(&'a self, home: &'a Path) -> Probe<'a, Usage> {
        Box::pin(async move {
            let output = self.probe(home, ["usage", "--json"]).await?;
            if !output.status.success() {
                return Err(ProbeUnavailable);
            }
            parse_usage(&output.stdout)
        })
    }
}
#[cfg(test)]
#[path = "antigravity_profile_adapter_test.rs"]
mod tests;
