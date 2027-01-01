//! Locate the SDK and qualify its bridge before allowing a session to start.
use crate::{
    client::{ClaudeSdkClient, Launch},
    protocol::BridgeError,
};
use router_clock::RuntimeClock;
use semver::Version;
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::process::Command;

const SDK: &str = "@anthropic-ai/claude-agent-sdk";
pub const QUALIFIED: &str = "0.3.341";

#[derive(Deserialize)]
struct Package {
    name: String,
    version: String,
}

pub struct Installation {
    pub launch: Launch,
    pub version: Version,
    pub node_version: Version,
}

/// Doctor can report an installed but unsupported package without granting a launch.
pub struct InspectionFailure {
    pub error: BridgeError,
    pub package: Option<(PathBuf, Version)>,
    pub node_version: Option<Version>,
}

#[derive(Default)]
struct LaunchEnvironment {
    clear: bool,
    values: BTreeMap<String, String>,
}

impl LaunchEnvironment {
    async fn output(&self, program: &Path, args: &[&str]) -> Option<String> {
        let mut command = Command::new(program);
        if self.clear {
            command.env_clear();
        } else {
            for (key, _) in std::env::vars_os() {
                if crate::process::is_rex_env_key(&key) {
                    command.env_remove(key);
                }
            }
        }
        // Forward only search paths from the launch overrides to package managers.
        for key in [
            "PATH",
            "HOME",
            "PNPM_HOME",
            "XDG_DATA_HOME",
            "XDG_CONFIG_HOME",
        ] {
            if let Some(value) = self.values.get(key) {
                command.env(key, value);
            }
        }
        let output = command.args(args).kill_on_drop(true).output().await.ok()?;
        successful_output(output.status.success(), &output.stdout)
    }

    async fn global_candidates(&self) -> Vec<PathBuf> {
        let mut paths = Vec::new();
        for pm in ["pnpm", "npm"] {
            let Some(root) = self
                .output(Path::new(pm), &["root", "-g"])
                .await
                .filter(|s| Path::new(s).is_absolute())
            else {
                continue;
            };
            let base = Path::new(&root);
            candidates(base, &mut paths);
            if pm == "pnpm"
                && let Ok(entries) = std::fs::read_dir(base)
            {
                let mut children: Vec<_> = entries
                    .flatten()
                    .map(|entry| entry.path().join("node_modules"))
                    .filter(|path| path.is_dir())
                    .collect();
                children.sort();
                for modules in children {
                    candidates(&modules, &mut paths);
                }
            }
        }
        paths
    }
}

fn successful_output(success: bool, stdout: &[u8]) -> Option<String> {
    success.then(|| String::from_utf8_lossy(stdout).trim().to_owned())
}

fn candidates(root: &Path, paths: &mut Vec<PathBuf>) {
    paths.push(root.join(SDK));
    let store = root.join(".pnpm");
    paths.push(store.join("node_modules").join(SDK));
    let mut versions = Vec::new();
    if let Ok(entries) = std::fs::read_dir(store) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if let Some(version) = name
                .strip_prefix("@anthropic-ai+claude-agent-sdk@")
                .and_then(|s| Version::parse(s.split('_').next()?).ok())
            {
                versions.push((version, entry.path().join("node_modules").join(SDK)));
            }
        }
    }
    versions.sort_by(|a, b| b.0.cmp(&a.0));
    paths.extend(versions.into_iter().map(|(_, p)| p));
}

fn read_package(path: PathBuf) -> Option<(PathBuf, Version)> {
    let module = if path.is_dir() {
        path.join("sdk.mjs")
    } else {
        path
    }
    .canonicalize()
    .ok()?;
    let package: Package =
        serde_json::from_slice(&std::fs::read(module.parent()?.join("package.json")).ok()?).ok()?;
    let version = package_version(&package)?;
    module.is_file().then_some((module, version))
}

fn package_version(package: &Package) -> Option<Version> {
    let version = Version::parse(&package.version).ok()?;
    (package.name == SDK).then_some(version)
}

fn supports_initialize_delivery(version: &Version) -> bool {
    version >= &Version::new(0, 3, 341)
}

pub async fn inspect_claude_sdk_installation(
    node: PathBuf,
    explicit: Option<PathBuf>,
    clock: Arc<dyn RuntimeClock>,
) -> Result<Installation, BridgeError> {
    inspect_claude_sdk_launch(node, explicit, clock, false, BTreeMap::new()).await
}

/// Use the same environment for the bridge handshake and the resulting session.
pub async fn inspect_claude_sdk_launch(
    node: PathBuf,
    explicit: Option<PathBuf>,
    clock: Arc<dyn RuntimeClock>,
    clear_environment: bool,
    environment: BTreeMap<String, String>,
) -> Result<Installation, BridgeError> {
    let sdk_path = explicit
        .or_else(|| {
            environment
                .get("SWITCHBOARD_CLAUDE_SDK_PATH")
                .map(PathBuf::from)
        })
        .or_else(|| {
            if clear_environment {
                None
            } else {
                std::env::var_os("SWITCHBOARD_CLAUDE_SDK_PATH").map(PathBuf::from)
            }
        });
    let environment = LaunchEnvironment {
        clear: clear_environment,
        values: environment,
    };
    inspect_installation(Some(node), sdk_path, clock, environment)
        .await
        .map_err(|failure| failure.error)
}

pub async fn inspect_claude_sdk_for_doctor(
    node: Option<PathBuf>,
    explicit: Option<PathBuf>,
    search_path: Option<&str>,
    clock: Arc<dyn RuntimeClock>,
) -> Result<Installation, Box<InspectionFailure>> {
    let mut environment = LaunchEnvironment::default();
    if let Some(path) = search_path {
        environment.values.insert("PATH".into(), path.to_owned());
    }
    inspect_installation(node, explicit, clock, environment).await
}

async fn inspect_installation(
    node: Option<PathBuf>,
    explicit: Option<PathBuf>,
    clock: Arc<dyn RuntimeClock>,
    environment: LaunchEnvironment,
) -> Result<Installation, Box<InspectionFailure>> {
    let mut package = None;
    let mut detected_node = None;
    let deadline = clock.monotonic_now().after(Duration::from_secs(30));
    let inspect = async {
        if let Some(program) = &node {
            detected_node = environment
                .output(program, &["--version"])
                .await
                .and_then(|raw| Version::parse(raw.trim_start_matches('v')).ok());
        }
        let (Some(node), Some(node_version)) =
            (node, detected_node.as_ref().filter(|v| v.major >= 22))
        else {
            package = explicit.and_then(read_package);
            return Err(BridgeError::NodeUnavailable);
        };
        let paths = match explicit {
            Some(path) => vec![path],
            None => environment.global_candidates().await,
        };
        for (sdk, version) in paths.into_iter().filter_map(read_package) {
            package.get_or_insert_with(|| (sdk.clone(), version.clone()));
            if !supports_initialize_delivery(&version) {
                continue;
            }
            let launch = Launch {
                node: node.clone(),
                sdk,
                clear_environment: environment.clear,
                environment: environment.values.clone(),
            };
            let Ok(client) = ClaudeSdkClient::connect(&launch, clock.clone()).await else {
                // The bridge handshake can time out on the same tick as discovery.
                if clock.monotonic_now() >= deadline {
                    return Err(BridgeError::Unavailable);
                }
                continue;
            };
            client.shutdown().await;
            return Ok(Installation {
                launch,
                version,
                node_version: node_version.clone(),
            });
        }
        Err(BridgeError::Installation)
    };
    // D204: Limit unresponsive node, pnpm or npm probes at startup and in doctor.
    // Discovery opens no live sessions and sends no prompts.
    router_clock::timeout_at(clock.as_ref(), deadline, inspect)
        .await
        .unwrap_or(Err(BridgeError::Unavailable))
        .inspect_err(|error| {
            crate::protocol::warn_bridge("sdk_discovery", &error.to_string());
        })
        .map_err(|error| {
            Box::new(InspectionFailure {
                error,
                package,
                node_version: detected_node,
            })
        })
}

#[cfg(test)]
#[path = "sdk_discovery_test.rs"]
mod tests;
