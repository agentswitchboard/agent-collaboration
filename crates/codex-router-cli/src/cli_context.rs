//! Process-independent CLI context, default router roots, and top-level help text.

use std::ffi::OsString;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};

pub(crate) const DEFAULT_ROUTER_ROOT_DIR: &str = ".codex-router";
#[cfg(all(debug_assertions, not(test)))]
const DEBUG_ROUTER_ROOT_ENV: &str = "CODEX_ROUTER_DEBUG_ROUTER_ROOT";
pub(crate) const DEBUG_APP_SERVER_SOCKET_ENV: &str = "CODEX_ROUTER_DEBUG_APP_SERVER_SOCKET";
#[cfg(all(debug_assertions, not(test)))]
const USE_HOME_DEFAULT_ENV: &str = "CODEX_ROUTER_USE_HOME_DEFAULT";
pub(crate) const DEFAULT_DEBUG_ROUTER_ROOT_DIR: &str = ".codex-router-debug";

pub(crate) fn default_router_root_option() -> Option<PathBuf> {
    let home = std::env::var_os("HOME");

    #[cfg(all(debug_assertions, not(test)))]
    {
        default_router_root_from_environment_option(
            home,
            std::env::var_os(DEBUG_ROUTER_ROOT_ENV),
            std::env::var_os(USE_HOME_DEFAULT_ENV),
            true,
        )
    }

    #[cfg(not(all(debug_assertions, not(test))))]
    {
        default_router_root_from_environment_option(home, None, None, false)
    }
}

pub(crate) fn default_router_root_from_environment_option(
    home: Option<OsString>,
    debug_router_root: Option<OsString>,
    use_home_default: Option<OsString>,
    use_debug_defaults: bool,
) -> Option<PathBuf> {
    let should_use_debug_defaults = use_debug_defaults && use_home_default.is_none();
    if should_use_debug_defaults
        && let Some(debug_root) = debug_router_root
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    {
        return Some(debug_root);
    }

    let home = home.filter(|value| !value.is_empty()).map(PathBuf::from)?;
    if should_use_debug_defaults {
        return Some(debug_default_router_root_for_home(&home));
    }

    Some(home.join(DEFAULT_ROUTER_ROOT_DIR))
}

pub(crate) fn debug_default_router_root_for_home(home: &Path) -> PathBuf {
    home.join(DEFAULT_DEBUG_ROUTER_ROOT_DIR)
}

pub(crate) fn app_server_socket_or_default(
    context: &CliContext,
    paths: &codex_native_integration::CodexPaths,
    isolated_debug: bool,
) -> Result<PathBuf, &'static str> {
    codex_native_integration::select_app_server_endpoint(
        codex_native_integration::AppServerEndpointSelection {
            paths,
            debug_defaults: isolated_debug,
            requested_socket: context.env_var(DEBUG_APP_SERVER_SOCKET_ENV),
        },
    )
}

#[cfg(test)]
pub(crate) fn validate_debug_app_server_socket(
    debug_socket: PathBuf,
) -> Result<PathBuf, &'static str> {
    if !debug_socket.is_absolute() {
        return Err("CODEX_ROUTER_DEBUG_APP_SERVER_SOCKET must be an absolute path");
    }
    let Some(parent) = debug_socket.parent() else {
        return Err("CODEX_ROUTER_DEBUG_APP_SERVER_SOCKET must have a dedicated parent directory");
    };
    if parent == Path::new("/") || parent == std::env::temp_dir() {
        return Err("CODEX_ROUTER_DEBUG_APP_SERVER_SOCKET must be inside a dedicated directory");
    }

    Ok(debug_socket)
}

/// Process-independent CLI environment.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CliContext {
    env: Vec<(String, String)>,
    current_dir: PathBuf,
}

impl CliContext {
    /// Creates a context from explicit environment pairs.
    #[must_use]
    pub fn new(env: Vec<(String, String)>) -> Self {
        Self {
            env,
            current_dir: current_dir_or_dot(),
        }
    }

    /// Creates a context from the current process environment.
    #[must_use]
    pub fn from_process() -> Self {
        Self {
            env: std::env::vars().collect(),
            current_dir: current_dir_or_dot(),
        }
    }

    /// Sets the current directory for process-independent tests.
    #[must_use]
    pub fn with_current_dir(mut self, current_dir: PathBuf) -> Self {
        self.current_dir = current_dir;
        self
    }

    pub(crate) fn env_var(&self, name: &str) -> Option<&str> {
        self.env
            .iter()
            .find(|(env_name, _)| env_name == name)
            .map(|(_, env_value)| env_value.as_str())
            .filter(|env_value| !env_value.is_empty())
    }

    pub(crate) fn stdout_is_terminal(&self) -> bool {
        if self.env_var("CODEX_ROUTER_FORCE_TTY").is_some() {
            return true;
        }
        if self.env_var("CODEX_ROUTER_FORCE_NON_TTY").is_some() {
            return false;
        }
        std::io::stdout().is_terminal()
    }

    pub(crate) fn stdin_is_terminal(&self) -> bool {
        if self.env_var("CODEX_ROUTER_FORCE_TTY").is_some() {
            return true;
        }
        if self.env_var("CODEX_ROUTER_FORCE_NON_TTY").is_some() {
            return false;
        }
        std::io::stdin().is_terminal()
    }

    pub(crate) fn stdout_terminal_width(&self) -> Option<usize> {
        self.env_var("CODEX_ROUTER_FORCE_TTY_WIDTH")
            .or_else(|| self.env_var("COLUMNS"))
            .and_then(|value| value.parse::<usize>().ok())
            .filter(|width| *width > 0)
    }
}

fn current_dir_or_dot() -> PathBuf {
    std::env::current_dir().unwrap_or_else(|_error| PathBuf::from("."))
}

pub(crate) const HELP_TEXT: &str = "\
codex-router

commands:
  setup show|apply|undo          Configure plain HTTP Router tools and allow rules
  serve                         Run the local Codex account router
  account disable --account <name>  Stop routing to an account
  account enable --account <name>   Resume routing to an account
  account login --provider <openai|claude> --label <name>  Add a provider OAuth account
  account list                  Show configured router accounts
  account set-weekly-floor      Set or disable an account weekly quota floor
  harness-account codex|floor   Manage isolated Codex profiles and weekly floors
  quota                         Show quota, refresh state, and next account
  quota refresh                 Refresh quota data now
  host                           Run the foreground shared Codex host
  host status                    Show shared host status
  host restart                   Replace the whole Host with this installed CLI
  host stop                      Stop the Host and every agent session it manages
  host app-server restart        Restart managed Codex without updating it
  host app-server update         Update managed Codex and activate it if changed
  host router restart            Restart the router when host-owned
  session default-workspace show|set|clear  Manage Mac and folder defaults\n  session admit [--workspace <id>]  Admit a chat you opened directly (see `session --help`)
  central serve --config FILE   Run a self-hosted central
  central login [--target FILE]   Sign in to Central as a person
  central workspaces [--target FILE]   List an organization’s workspaces through Sign-in
  central workspace create [--target FILE] --name <NAME> [--description <DESC>] [--json]  Create an organization workspace
  central approvals             List, read or answer Central approvals
  central schedules list|disable|enable  Manage an organization's schedules
  central wakes retired|retry|discard    Manage retired wake deliveries
  central work-log delete-text WORKSPACE_ID ENTRY_ID --confirm-permanent-delete  Permanently erase entry text
  enroll --organization <uuid> --sign-in <https-origin>  Enroll this Mac
  enrollment status             Show this Mac's stored enrollment
  doctor                        Diagnose local router setup
  profile print                 Print the Codex profile snippet

Collaboration: run agent-collaboration --help.
";

#[cfg(test)]
pub(crate) fn default_router_root_from_environment(
    home: Option<OsString>,
    debug_router_root: Option<OsString>,
    use_home_default: Option<OsString>,
    use_debug_defaults: bool,
) -> Result<PathBuf, super::CliError> {
    default_router_root_from_environment_option(
        home,
        debug_router_root,
        use_home_default,
        use_debug_defaults,
    )
    .ok_or(super::CliError::HomeDirectoryUnavailable)
}
