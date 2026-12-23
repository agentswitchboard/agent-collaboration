use crate::{GrokAdapterError as Error, GrokLaunchEnvironment, GrokProfileHome};
use std::{path::Path, process::Stdio};
use zeroize::Zeroizing;
pub type CliOutput = Result<Zeroizing<Vec<u8>>, Error>;
pub trait GrokCliPort: Send + Sync {
    fn probe_usage_json(
        &self,
        home: &GrokProfileHome,
        executable: &Path,
    ) -> impl Future<Output = CliOutput> + Send;
    fn probe_auth_status(
        &self,
        home: &GrokProfileHome,
        executable: &Path,
    ) -> impl Future<Output = CliOutput> + Send;
    fn start_device_login(
        &self,
        home: &GrokProfileHome,
        executable: &Path,
    ) -> impl Future<Output = CliOutput> + Send;
}
pub struct SystemGrokCliPort;

pub(crate) fn headless_usage_refusal(bytes: &[u8]) -> bool {
    let Ok(message) = std::str::from_utf8(bytes) else {
        return false;
    };
    let message = message.trim();
    let message = message.strip_prefix("Error: ").unwrap_or(message);
    let message = message.strip_prefix("`grok usage` ").unwrap_or(message);
    message.starts_with("can't show your plan's usage here yet")
}

async fn invoke(home: &GrokProfileHome, exe: &Path, args: &[&str]) -> CliOutput {
    let env = GrokLaunchEnvironment::isolated(home)?;
    let mut cmd = tokio::process::Command::new(exe);
    cmd.kill_on_drop(true)
        .env_clear()
        .envs(env.entries().iter().map(|(k, v)| (k, v)))
        .current_dir(home.root())
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::piped());
    cmd.arg("--leader-socket").arg(home.leader_socket());
    let output = cmd.output().await.map_err(|_| Error::CliFailed)?;
    let bytes = Zeroizing::new(output.stdout);
    let stderr = Zeroizing::new(output.stderr);
    if !output.status.success() {
        if args == ["usage", "--json"]
            && (headless_usage_refusal(&bytes)
                || (bytes.is_empty() && headless_usage_refusal(&stderr)))
        {
            return Err(Error::HeadlessUsageRefused);
        }
        return Err(Error::CliFailed);
    }
    Ok(bytes)
}
impl GrokCliPort for SystemGrokCliPort {
    async fn probe_usage_json(&self, home: &GrokProfileHome, exe: &Path) -> CliOutput {
        invoke(home, exe, &["usage", "--json"]).await
    }
    async fn probe_auth_status(&self, home: &GrokProfileHome, exe: &Path) -> CliOutput {
        self.probe_usage_json(home, exe).await
    }
    async fn start_device_login(&self, home: &GrokProfileHome, exe: &Path) -> CliOutput {
        invoke(home, exe, &["login", "--device-auth"]).await
    }
}
