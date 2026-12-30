use super::HostResult;
use clap::Parser;
use serde::{Deserialize, Serialize};
use std::path::{Component, Path, PathBuf};

#[derive(Parser)]
pub(super) struct Arguments {
    #[arg(
        long,
        conflicts_with = "resume_run_directory",
        required_unless_present = "resume_run_directory"
    )]
    run_directory: Option<PathBuf>,
    #[arg(long)]
    resume_run_directory: Option<PathBuf>,
    #[arg(long)]
    admit_directory: Option<PathBuf>,
    #[arg(long,requires_all=["port","claude_acp_executable","proxy_root"])]
    router_binary: Option<PathBuf>,
    #[arg(long, requires = "router_binary")]
    port: Option<u16>,
    #[arg(long, requires_all=["claude_acp_executable","router_binary"])]
    proxy_root: Option<PathBuf>,
    #[arg(long,required_unless_present_any=["cursor_acp_executable","antigravity_acp_executable","codex_executable"])]
    claude_acp_executable: Option<PathBuf>,
    #[arg(long, allow_hyphen_values = true, requires = "claude_acp_executable")]
    claude_acp_arguments: Vec<String>,
    #[arg(long)]
    cursor_acp_executable: Option<PathBuf>,
    #[arg(long, allow_hyphen_values = true, requires = "cursor_acp_executable")]
    cursor_acp_arguments: Vec<String>,
    #[arg(long)]
    antigravity_acp_executable: Option<PathBuf>,
    #[arg(
        long,
        allow_hyphen_values = true,
        requires = "antigravity_acp_executable"
    )]
    antigravity_acp_arguments: Vec<String>,
    #[arg(long)]
    codex_executable: Option<PathBuf>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum LaunchMode {
    Fresh,
    Resume,
}
#[derive(Deserialize, Serialize, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct ProviderCommand {
    pub executable: PathBuf,
    pub arguments: Vec<String>,
}
pub(super) struct ClaudeProxy {
    pub root: PathBuf,
    pub binary: PathBuf,
    pub port: u16,
    pub claude: PathBuf,
}
pub(super) struct LaunchOptions {
    pub run: PathBuf,
    pub mode: LaunchMode,
    pub admit_directory: Option<PathBuf>,
    pub claude: Option<ProviderCommand>,
    pub cursor: Option<ProviderCommand>,
    pub antigravity: Option<ProviderCommand>,
    pub codex_executable: Option<PathBuf>,
    pub proxy: Option<ClaudeProxy>,
}
impl LaunchOptions {
    pub fn harness(&self) -> &'static str {
        if self.claude.is_some() {
            "claude"
        } else if self.antigravity.is_some() {
            "antigravity"
        } else if self.cursor.is_some() {
            "cursor"
        } else {
            "codex"
        }
    }
    pub fn router_root(&self) -> PathBuf {
        self.run.join("router-root")
    }
}
fn executable(path: PathBuf) -> HostResult<PathBuf> {
    if !path.is_absolute() || !path.is_file() {
        return Err("expected absolute executable file".into());
    }
    Ok(path)
}
fn validate_admit_directory(
    admit: PathBuf,
    raw_run: &Path,
    canonical_run: &Path,
) -> HostResult<PathBuf> {
    if !admit.is_absolute() {
        return Err("admit directory must be an absolute path inside the run directory".into());
    }
    let relative = admit
        .strip_prefix(canonical_run)
        .or_else(|_| admit.strip_prefix(raw_run))
        .map_err(|_| "admit directory must be inside the run directory")?;
    if relative.as_os_str().is_empty()
        || relative
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err("admit directory must be a normal subdirectory of the run directory".into());
    }
    Ok(canonical_run.join(relative))
}
impl Arguments {
    pub fn validate(self, home: &Path, claude: Option<PathBuf>) -> HostResult<LaunchOptions> {
        let (path, mode) = match (self.run_directory, self.resume_run_directory) {
            (Some(path), None) => (path, LaunchMode::Fresh),
            (None, Some(path)) => (path, LaunchMode::Resume),
            _ => return Err("choose fresh or resume".into()),
        };
        let tmp = Path::new("/tmp").canonicalize()?;
        if !path.is_absolute() || path.parent().ok_or("missing parent")?.canonicalize()? != tmp {
            return Err("run directory must be directly beneath /tmp".into());
        }
        let run = tmp.join(path.file_name().ok_or("missing run name")?);
        let admit_directory = self
            .admit_directory
            .map(|admit| validate_admit_directory(admit, &path, &run))
            .transpose()?;
        let proxy = if let Some(root) = self.proxy_root {
            let port = self.port.ok_or("missing port")?;
            if matches!(port, 0 | 8787 | 8788 | 19741..=19743 | 43127) {
                return Err("protected port".into());
            }

            let protected = home.join(".codex-router");
            codex_native_integration::validate_debug_directory(&root, &protected)?;
            let root = root.canonicalize()?;
            if run.starts_with(&root) || root.starts_with(&run) {
                return Err("proxy overlaps Host state".into());
            }
            for name in ["provider-proxy.sqlite", "secrets"] {
                let path = root.join(name);
                if path.canonicalize()? != path {
                    return Err("linked proxy state".into());
                }
            }
            Some(ClaudeProxy {
                port,
                root,
                binary: executable(self.router_binary.ok_or("missing router")?)?,
                claude: executable(claude.ok_or("missing CLAUDE_CODE_EXECUTABLE")?)?,
            })
        } else {
            None
        };
        let provider = |path: Option<PathBuf>,
                        arguments: Vec<String>|
         -> HostResult<Option<ProviderCommand>> {
            Ok(path
                .map(executable)
                .transpose()?
                .map(|executable| ProviderCommand {
                    executable,
                    arguments,
                }))
        };
        Ok(LaunchOptions {
            mode,
            run,
            admit_directory,
            claude: provider(self.claude_acp_executable, self.claude_acp_arguments)?,
            cursor: provider(self.cursor_acp_executable, self.cursor_acp_arguments)?,
            antigravity: provider(
                self.antigravity_acp_executable,
                self.antigravity_acp_arguments,
            )?,
            codex_executable: self.codex_executable.map(executable).transpose()?,
            proxy,
        })
    }
}
#[cfg(test)]
#[path = "launch_options_test.rs"]
mod tests;
