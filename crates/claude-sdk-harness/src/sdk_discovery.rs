use crate::{
    client::{ClaudeSdkClient, Launch},
    protocol::BridgeError,
};
use router_clock::RuntimeClock;
use semver::Version;
use serde::Deserialize;
use std::{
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
    pub warning: Option<&'static str>,
}
async fn output(program: &Path, args: &[&str]) -> Option<String> {
    let output = Command::new(program)
        .args(args)
        .kill_on_drop(true)
        .output()
        .await
        .ok()?;
    successful_output(output.status.success(), &output.stdout)
}
fn successful_output(success: bool, stdout: &[u8]) -> Option<String> {
    success.then(|| String::from_utf8_lossy(stdout).trim().to_owned())
}
fn candidates(root: &Path, normal: &mut Vec<PathBuf>, peers: &mut Vec<PathBuf>) {
    normal.push(root.join(SDK));
    let store = root.join(".pnpm");
    normal.push(store.join("node_modules").join(SDK));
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
            if name.contains("claude-agent-acp@") {
                peers.push(entry.path().join("node_modules").join(SDK));
            }
        }
    }
    versions.sort_by(|a, b| b.0.cmp(&a.0));
    normal.extend(versions.into_iter().map(|(_, p)| p));
    for path in [
        "@agentclientprotocol/claude-agent-acp",
        "@zed-industries/claude-agent-acp",
        "claude-agent-acp",
    ] {
        let peer = root.join(path);
        peers.push(peer.join("node_modules").join(SDK));
        if let Ok(real) = peer.canonicalize()
            && let Some(base) = real.ancestors().find(|p| p.ends_with("node_modules"))
        {
            peers.push(base.join(SDK));
        }
    }
}
fn validate(path: PathBuf) -> Option<(PathBuf, Version)> {
    let module = if path.is_dir() {
        path.join("sdk.mjs")
    } else {
        path
    }
    .canonicalize()
    .ok()?;
    let package: Package =
        serde_json::from_slice(&std::fs::read(module.parent()?.join("package.json")).ok()?).ok()?;
    let version = validated_version(&package)?;
    module.is_file().then_some((module, version))
}
fn validated_version(package: &Package) -> Option<Version> {
    let version = Version::parse(&package.version).ok()?;
    (package.name == SDK && version >= Version::new(0, 3, 341)).then_some(version)
}
pub async fn inspect_claude_sdk_installation(
    node: PathBuf,
    explicit: Option<PathBuf>,
    clock: Arc<dyn RuntimeClock>,
) -> Result<Installation, BridgeError> {
    let inspect = async {
        let raw = output(&node, &["--version"])
            .await
            .ok_or(BridgeError::NodeUnavailable)?;
        let node_version = Version::parse(raw.trim_start_matches('v'))
            .map_err(|_| BridgeError::NodeUnavailable)?;
        if node_version.major < 22 {
            return Err(BridgeError::NodeUnavailable);
        }
        let mut paths = Vec::new();
        let mut peers = Vec::new();
        if let Some(path) =
            explicit.or_else(|| std::env::var_os("SWITCHBOARD_CLAUDE_SDK_PATH").map(PathBuf::from))
        {
            paths.push(path)
        } else {
            for pm in ["pnpm", "npm"] {
                if let Some(root) = output(Path::new(pm), &["root", "-g"])
                    .await
                    .filter(|s| Path::new(s).is_absolute())
                {
                    let base = Path::new(&root);
                    candidates(base, &mut paths, &mut peers);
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
                            candidates(&modules, &mut paths, &mut peers);
                        }
                    }
                }
            }
        }
        for (path, peer) in paths
            .into_iter()
            .map(|p| (p, false))
            .chain(peers.into_iter().map(|p| (p, true)))
        {
            if let Some((sdk, version)) = validate(path) {
                let launch = Launch {
                    node: node.clone(),
                    sdk,
                    clear_environment: false,
                    environment: Default::default(),
                };
                let Ok(client) = ClaudeSdkClient::connect(&launch, clock.clone()).await else {
                    continue;
                };
                client.shutdown().await;
                return Ok(Installation{launch,version,node_version,warning:peer.then_some("Using Claude ACP's SDK dependency. Install directly with pnpm add -g @anthropic-ai/claude-agent-sdk@0.3.341")});
            }
        }
        Err(BridgeError::Installation)
    };
    // D204: Limit unresponsive node, pnpm or npm probes at startup and in doctor.
    // Discovery opens no live sessions and sends no prompts.
    router_clock::timeout(clock.as_ref(), Duration::from_secs(30), inspect)
        .await
        .map_err(|_| BridgeError::Unavailable)?
}

#[cfg(test)]
#[path = "sdk_discovery_test.rs"]
mod tests;
