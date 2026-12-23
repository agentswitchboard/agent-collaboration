use crate::{CursorAdapterError as Error, CursorLaunchEnvironment, CursorProfileHome};
use std::{path::Path, process::Stdio};
use zeroize::Zeroizing;
pub type CliOutput = Result<Zeroizing<Vec<u8>>, Error>;
pub trait CursorCliPort: Send + Sync {
    fn probe_status_json(
        &self,
        home: &CursorProfileHome,
        executable: &Path,
    ) -> impl Future<Output = CliOutput> + Send;
    fn start_login(
        &self,
        home: &CursorProfileHome,
        executable: &Path,
    ) -> impl Future<Output = CliOutput> + Send;
}
pub struct SystemCursorCliPort;
async fn invoke(home: &CursorProfileHome, exe: &Path, args: &[&str]) -> CliOutput {
    let env = CursorLaunchEnvironment::isolated(home)?;
    let mut cmd = tokio::process::Command::new(exe);
    cmd.kill_on_drop(true)
        .env_clear()
        .envs(env.entries().iter().map(|(k, v)| (k, v)))
        .current_dir(home.root())
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null());

    let output = cmd.output().await.map_err(|_| Error::Unavailable)?;
    let bytes = Zeroizing::new(output.stdout);
    if !output.status.success() {
        return Err(Error::Unavailable);
    }
    Ok(bytes)
}
impl CursorCliPort for SystemCursorCliPort {
    async fn probe_status_json(&self, home: &CursorProfileHome, exe: &Path) -> CliOutput {
        invoke(home, exe, &["status", "--format", "json"]).await
    }
    async fn start_login(&self, home: &CursorProfileHome, exe: &Path) -> CliOutput {
        invoke(home, exe, &["login"]).await
    }
}
