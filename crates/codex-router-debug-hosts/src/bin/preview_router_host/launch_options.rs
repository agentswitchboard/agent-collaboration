//! The preview Mac's command line and every guard that keeps it away from the owner's Router.

use super::PreviewResult;
use clap::Parser;
use reqwest::Url;
use std::{
    ffi::{OsStr, OsString},
    net::SocketAddr,
    os::unix::fs::MetadataExt as _,
    path::{Path, PathBuf},
};
use switchboard_machine_enrollment::OrganizationId;

/// Marks a lasting account root; only `preview init-root` writes it.
pub(super) const ACCOUNTS_ROOT_SENTINEL: &str = "preview-accounts-root-v1";
const STATE_SENTINEL: &str = ".preview-state";
/// The production Router's, the debug Router's and the older Router's ports.
const PROTECTED_PORTS: [u16; 7] = [8787, 8788, 18787, 18788, 19741, 19742, 19743];
/// The owner's folders that no preview path may be, contain or lie in.
const PROTECTED_FOLDERS: [&str; 3] = [".codex-router", ".codex-router-debug", ".codex"];
/// `sockaddr_un` holds 104 bytes on macOS with its terminator.
const SOCKET_PATH_LIMIT: usize = 100;
const MACHINE_LABEL_LIMIT: usize = 256;
/// Keeps the Antigravity CLI's tokens in files below the isolated `HOME`.
const ANTIGRAVITY_FILE_TOKENS: &str = "AGY_CLI_FORCE_FILE_TOKEN_STORAGE";

/// Runs one isolated preview Mac. Debug builds only.
#[derive(Parser)]
pub(super) struct Arguments {
    #[arg(long)]
    resume: bool,
    #[arg(long)]
    router_root: PathBuf,
    /// The account's home from the password database, never the isolated `HOME`.
    #[arg(long)]
    real_owner_home: PathBuf,
    #[arg(long)]
    router_binary: PathBuf,
    #[arg(long)]
    codex_home: PathBuf,
    #[arg(long)]
    app_server_socket: PathBuf,
    #[arg(long)]
    port: u16,
    #[arg(long)]
    codex_proxy_port: Option<u16>,
    #[arg(long)]
    codex_token_file: Option<PathBuf>,
    #[arg(long)]
    mcp_bind: SocketAddr,
    #[arg(long)]
    sign_in_origin: Url,
    #[arg(long)]
    central_link_origin: Url,
    #[arg(long)]
    organization_id: OrganizationId,
    #[arg(long)]
    machine_label: String,
}

/// What the process inherited, read once at the entry point.
pub(super) struct InheritedEnvironment {
    pub home: Option<OsString>,
    pub codex_home: Option<OsString>,
    pub antigravity_file_tokens: Option<OsString>,
    /// The account's home from the password database.
    pub account_home: PathBuf,
    pub user_id: u32,
}

impl InheritedEnvironment {
    pub fn read() -> PreviewResult<Self> {
        let user_id = nix::unistd::geteuid();
        let account = nix::unistd::User::from_uid(user_id)?
            .ok_or("the password database does not know this user")?;
        Ok(Self {
            home: std::env::var_os("HOME"),
            codex_home: std::env::var_os("CODEX_HOME"),
            antigravity_file_tokens: std::env::var_os(ANTIGRAVITY_FILE_TOKENS),
            account_home: account.dir,
            user_id: user_id.as_raw(),
        })
    }
}

#[derive(Debug, Clone)]
pub(super) struct CodexProxyOverride {
    pub port: u16,
    pub token_file: PathBuf,
}

fn codex_proxy_override(
    port: Option<u16>,
    file: Option<PathBuf>,
    account_home: &Path,
) -> PreviewResult<Option<CodexProxyOverride>> {
    let (port, file) = match (port, file) {
        (None, None) => return Ok(None),
        (Some(port), Some(file)) => (port, file),
        _ => return Err("pass --codex-proxy-port and --codex-token-file together".into()),
    };
    require_free_choice_of_port(port)?;
    if !file.is_absolute() {
        return Err("--codex-token-file must be absolute".into());
    }
    let token_file = file.canonicalize()?;
    for name in [".codex", ".codex-router"] {
        let protected = account_home.join(name);
        if file.starts_with(&protected) || token_file.starts_with(&protected) {
            return Err("refusing production credentials for --codex-token-file".into());
        }
    }
    if !token_file.is_file() {
        return Err("--codex-token-file must name a regular file".into());
    }
    Ok(Some(CodexProxyOverride { port, token_file }))
}

/// Every value checked; nothing after this looks at the raw arguments again.
#[derive(Debug)]
pub(super) struct PreviewLaunch {
    pub resume: bool,
    pub codex_proxy: Option<CodexProxyOverride>,
    pub router_root: PathBuf,
    pub home: PathBuf,
    pub router_binary: PathBuf,
    pub codex_home: PathBuf,
    pub app_server_socket: PathBuf,
    pub port: u16,
    pub mcp_bind: SocketAddr,
    pub sign_in_origin: Url,
    pub central_link_origin: Url,
    pub organization_id: OrganizationId,
    pub machine_label: String,
}

impl Arguments {
    pub fn validate(self, inherited: &InheritedEnvironment) -> PreviewResult<PreviewLaunch> {
        let account_home = inherited.account_home.canonicalize()?;
        if self.real_owner_home.canonicalize()? != account_home {
            return Err("--real-owner-home is not this account's home".into());
        }
        let home = isolated_home(inherited, &account_home)?;
        require_dedicated_folder(&self.router_root, &account_home)?;
        require_dedicated_folder(&self.codex_home, &account_home)?;
        require_private_folder(&self.router_root, inherited.user_id)?;
        require_private_folder(&self.codex_home, inherited.user_id)?;
        if inherited.codex_home.as_deref() != Some(self.codex_home.as_os_str()) {
            return Err("CODEX_HOME must name the same folder as --codex-home".into());
        }
        require_preview_root(&self.router_root)?;
        // An agent may read its own home; the root beside it holds the accounts' secrets.
        if home
            .canonicalize()?
            .starts_with(self.router_root.canonicalize()?)
        {
            return Err("HOME must lie beside --router-root, not in it".into());
        }
        require_app_server_socket(&self.app_server_socket, &account_home, inherited.user_id)?;
        let router_binary = require_router_binary(&self.router_binary)?;
        require_free_choice_of_port(self.port)?;
        require_free_choice_of_port(self.mcp_bind.port())?;
        if self.port == self.mcp_bind.port() {
            return Err("the proxy and the MCP listener need two ports".into());
        }
        if self.mcp_bind.ip() != std::net::Ipv4Addr::LOCALHOST {
            return Err("--mcp-bind must be 127.0.0.1".into());
        }
        let label = self.machine_label.trim();
        if label.is_empty()
            || label.len() > MACHINE_LABEL_LIMIT
            || label.chars().any(char::is_control)
        {
            return Err("--machine-label must be 1 to 256 printable bytes".into());
        }
        Ok(PreviewLaunch {
            resume: self.resume,
            codex_proxy: codex_proxy_override(
                self.codex_proxy_port,
                self.codex_token_file,
                &account_home,
            )?,
            home,
            router_binary,
            app_server_socket: self.app_server_socket,
            port: self.port,
            mcp_bind: self.mcp_bind,
            sign_in_origin: loopback_origin(self.sign_in_origin, "http")?,
            central_link_origin: loopback_origin(self.central_link_origin, "ws")?,
            organization_id: self.organization_id,
            machine_label: label.to_owned(),
            router_root: self.router_root,
            codex_home: self.codex_home,
        })
    }
}

/// The agents inherit `HOME`, so the owner's own would hand them the production tools.
fn isolated_home(inherited: &InheritedEnvironment, account_home: &Path) -> PreviewResult<PathBuf> {
    if inherited.antigravity_file_tokens.as_deref() != Some(OsStr::new("1")) {
        return Err("AGY_CLI_FORCE_FILE_TOKEN_STORAGE must be 1: Antigravity would otherwise use the login Keychain".into());
    }
    let home = PathBuf::from(inherited.home.as_ref().ok_or("HOME is not set")?);
    require_dedicated_folder(&home, account_home)?;
    require_private_folder(&home, inherited.user_id)?;
    Ok(home)
}

fn require_dedicated_folder(folder: &Path, account_home: &Path) -> PreviewResult<()> {
    for name in PROTECTED_FOLDERS {
        codex_native_integration::validate_debug_directory(folder, &account_home.join(name))
            .map_err(|reason| format!("{}: {reason}", folder.display()))?;
    }
    Ok(())
}

fn require_private_folder(folder: &Path, user_id: u32) -> PreviewResult<()> {
    let metadata = folder
        .symlink_metadata()
        .map_err(|error| format!("{}: {error}", folder.display()))?;
    if !metadata.is_dir() || metadata.uid() != user_id || metadata.mode() & 0o7777 != 0o700 {
        return Err(format!("{} must be your own 0700 folder", folder.display()).into());
    }
    Ok(())
}

/// A populated temporary root also needs proof that it belongs to a preview.
fn require_preview_root(root: &Path) -> PreviewResult<()> {
    let resolved = root.canonicalize()?;
    let temporary = [PathBuf::from("/tmp"), std::env::temp_dir()]
        .iter()
        .filter_map(|folder| folder.canonicalize().ok())
        .any(|folder| resolved.starts_with(folder));
    let lasting = root
        .join(ACCOUNTS_ROOT_SENTINEL)
        .symlink_metadata()
        .is_ok_and(|metadata| metadata.is_file());
    let in_preview = resolved.parent().is_some_and(|parent| {
        parent
            .join(STATE_SENTINEL)
            .symlink_metadata()
            .is_ok_and(|metadata| metadata.is_file())
    });
    if lasting || (temporary && (in_preview || std::fs::read_dir(root)?.next().is_none())) {
        return Ok(());
    }
    Err(format!("{} lacks positive preview ownership", root.display()).into())
}

fn require_app_server_socket(
    socket: &Path,
    account_home: &Path,
    user_id: u32,
) -> PreviewResult<()> {
    if socket.as_os_str().len() >= SOCKET_PATH_LIMIT {
        return Err("--app-server-socket is too long for a Unix socket".into());
    }
    let folder = socket
        .parent()
        .ok_or("--app-server-socket needs a folder")?;
    require_dedicated_folder(folder, account_home)?;
    require_private_folder(folder, user_id)
}

fn require_router_binary(binary: &Path) -> PreviewResult<PathBuf> {
    if !binary.is_absolute() || !binary.is_file() {
        return Err("--router-binary must be the absolute path of a built codex-router".into());
    }
    let resolved = binary.canonicalize()?;
    if resolved.starts_with("/opt/homebrew") {
        return Err("--router-binary is the installed Router, not a build under test".into());
    }
    Ok(resolved)
}

fn require_free_choice_of_port(port: u16) -> PreviewResult<()> {
    if port == 0 || PROTECTED_PORTS.contains(&port) {
        return Err(format!("port {port} is not available to a preview").into());
    }
    Ok(())
}

fn loopback_origin(origin: Url, scheme: &str) -> PreviewResult<Url> {
    let Some(port) = origin.port() else {
        return Err(format!("expected {scheme}://127.0.0.1:PORT").into());
    };
    require_free_choice_of_port(port)?;
    let is_numeric_loopback = origin.host_str() == Some("127.0.0.1");
    if origin.scheme() != scheme
        || !is_numeric_loopback
        || origin.path() != "/"
        || origin.query().is_some()
        || origin.fragment().is_some()
        || !origin.username().is_empty()
        || origin.password().is_some()
    {
        return Err(format!("expected {scheme}://127.0.0.1:PORT").into());
    }
    Ok(origin)
}

#[cfg(test)]
#[path = "launch_options_test.rs"]
pub(crate) mod tests;
