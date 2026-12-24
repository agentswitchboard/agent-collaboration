use super::HostResult;
use clap::Parser;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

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
    #[arg(long,requires_all=["port","claude_acp_executable"])]
    router_binary: Option<PathBuf>,
    #[arg(long, requires = "router_binary")]
    port: Option<u16>,
    #[arg(long, requires = "claude_acp_executable")]
    proxy_root: Option<PathBuf>,
    #[arg(long,requires_all=["router_binary","proxy_root"],conflicts_with_all=["cursor_acp_executable","antigravity_acp_executable"],required_unless_present_any=["cursor_acp_executable","antigravity_acp_executable"])]
    claude_acp_executable: Option<PathBuf>,
    #[arg(long, allow_hyphen_values = true, requires = "claude_acp_executable")]
    claude_acp_arguments: Vec<String>,
    #[arg(long)]
    cursor_acp_executable: Option<PathBuf>,
    #[arg(long, allow_hyphen_values = true, requires = "cursor_acp_executable")]
    cursor_acp_arguments: Vec<String>,
    #[arg(long,requires="antigravity_profile_home", conflicts_with_all=["cursor_acp_executable","cursor_acp_arguments","claude_acp_executable","claude_acp_arguments","proxy_root","router_binary","port"])]
    antigravity_acp_executable: Option<PathBuf>,
    #[arg(long,requires="antigravity_acp_executable",conflicts_with_all=["cursor_acp_executable","claude_acp_executable"])]
    antigravity_profile_home: Option<PathBuf>,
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
pub(super) enum ProviderLaunch {
    Claude(ClaudeProxy),
    Cursor,
    Antigravity { profile_home: PathBuf },
}
pub(super) struct LaunchOptions {
    pub run: PathBuf,
    pub mode: LaunchMode,
    pub provider: ProviderCommand,
    pub launch: ProviderLaunch,
}
impl LaunchOptions {
    pub fn harness(&self) -> &'static str {
        match self.launch {
            ProviderLaunch::Claude(_) => "claude",
            ProviderLaunch::Cursor => "cursor",
            ProviderLaunch::Antigravity { .. } => "antigravity",
        }
    }
    pub fn antigravity_home(&self) -> Option<&Path> {
        match &self.launch {
            ProviderLaunch::Antigravity { profile_home } => Some(profile_home),
            ProviderLaunch::Claude(_) | ProviderLaunch::Cursor => None,
        }
    }
    pub fn proxy(&self) -> Option<&ClaudeProxy> {
        if let ProviderLaunch::Claude(proxy) = &self.launch {
            Some(proxy)
        } else {
            None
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
        let (provider, launch) = match (
            self.claude_acp_executable,
            self.cursor_acp_executable,
            self.antigravity_acp_executable,
        ) {
            (Some(adapter), None, None) => {
                let port = self.port.ok_or("missing port")?;
                if matches!(port, 0 | 8787 | 8788 | 19741..=19743 | 43127) {
                    return Err("protected port".into());
                }
                let root = self.proxy_root.ok_or("missing proxy root")?;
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
                (
                    ProviderCommand {
                        executable: executable(adapter)?,
                        arguments: self.claude_acp_arguments,
                    },
                    ProviderLaunch::Claude(ClaudeProxy {
                        port,
                        root,
                        binary: executable(self.router_binary.ok_or("missing router")?)?,
                        claude: executable(claude.ok_or("missing CLAUDE_CODE_EXECUTABLE")?)?,
                    }),
                )
            }
            (None, Some(cursor), None) => (
                ProviderCommand {
                    executable: executable(cursor)?,
                    arguments: self.cursor_acp_arguments,
                },
                ProviderLaunch::Cursor,
            ),
            (None, None, Some(agent)) => {
                (
                    ProviderCommand {
                        executable: executable(agent)?,
                        arguments: Vec::new(),
                    },
                    ProviderLaunch::Antigravity {
                        profile_home: {
                            let profile = self
                                .antigravity_profile_home
                                .ok_or("missing profile home")?;
                            if !profile.is_absolute()
                                || profile.starts_with(home.join(".codex-router"))
                                || profile.starts_with(&run)
                            {
                                return Err("Antigravity profile must be absolute and outside production and run directories".into());
                            }
                            super::host_context::private_directory(&profile)?;
                            codex_router_state::antigravity_accounts::AntigravityProfileHome::parse(&profile)?;
                            profile
                        },
                    },
                )
            }
            _ => return Err("choose exactly one provider".into()),
        };
        Ok(LaunchOptions {
            mode,
            run,
            provider,
            launch,
        })
    }
}
#[cfg(test)]
#[path = "launch_options_test.rs"]
mod tests;
