//! Qualify the existing official Claude installation before adapting its launch.

use crate::ClaudeSkillSource;
use acp_client_runtime::ExternalProviderLaunch;
use serde::Deserialize;
use session_event_model::SkillSourceError;
use std::time::Duration;
use std::{
    ffi::OsString,
    future::Future,
    path::{Path, PathBuf},
};
use tokio::process::Command;

const METADATA_MODULE: &str = include_str!("claude_metadata.mjs");

/// The npm package that provides Claude's ACP adapter.
pub const CLAUDE_ACP_PACKAGE_NAME: &str = "@agentclientprotocol/claude-agent-acp";

/// The one `claude-agent-acp` release this Router qualifies: its v1 protocol
/// router and the session hooks the Router's entry decorates.
pub const QUALIFIED_CLAUDE_ACP_VERSION: &str = "0.117.0";

/// The `@anthropic-ai/claude-agent-sdk` release the qualified adapter resolves.
pub const QUALIFIED_CLAUDE_SDK_VERSION: &str = "0.3.341";

pub struct PreparedClaudeLaunch {
    pub launch: ExternalProviderLaunch,
    pub skill_source: ClaudeSkillSource,
    pub qualification: Result<ClaudeLaunchIdentity, ClaudeLaunchUnavailable>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClaudeLaunchIdentity {
    pub library: PathBuf,
    pub serve: PathBuf,
    pub protocol: PathBuf,
    pub sdk: PathBuf,
    pub node: PathBuf,
    pub node_version: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ClaudeLaunchUnavailable {
    UnsupportedArguments,
    ExecutableUnavailable,
    UnrecognizedShim,
    UnqualifiedPackage,
    NodeUnavailable,
    PublicApiUnavailable,
}

#[derive(Deserialize)]
struct PackageManifest {
    name: String,
    version: String,
    bin: Option<serde_json::Value>,
    exports: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct QualifiedImports {
    protocol: PathBuf,
    sdk: PathBuf,
    node_version: String,
}

pub async fn prepare_claude_launch<Deadline: Future<Output = ()>>(
    mut launch: ExternalProviderLaunch,
    deadline: impl FnOnce(Duration) -> Deadline,
) -> PreparedClaudeLaunch {
    let qualification = qualify_launch(&launch, deadline)
        .await
        .and_then(|identity| {
            let modules = [
                file_url(&identity.serve)?,
                file_url(&identity.protocol)?,
                file_url(&identity.sdk)?,
            ];
            Ok((identity, modules))
        });
    match qualification {
        Ok((identity, modules)) => {
            launch.executable = identity.node.clone();
            launch.arguments = vec![
                "--input-type=module".into(),
                "--eval".into(),
                METADATA_MODULE.into(),
                "--".into(),
            ];
            launch.arguments.extend(modules);
            PreparedClaudeLaunch {
                launch,
                skill_source: ClaudeSkillSource::Annotated,
                qualification: Ok(identity),
            }
        }
        Err(reason) => PreparedClaudeLaunch {
            launch,
            skill_source: ClaudeSkillSource::Unavailable(SkillSourceError::UnqualifiedLaunch),
            qualification: Err(reason),
        },
    }
}

fn file_url(path: &Path) -> Result<String, ClaudeLaunchUnavailable> {
    // Module paths have been canonicalized; URL conversion preserves spaces and Unicode.
    url::Url::from_file_path(path)
        .map(Into::into)
        .map_err(|()| ClaudeLaunchUnavailable::UnqualifiedPackage)
}

async fn qualify_launch<Deadline: Future<Output = ()>>(
    launch: &ExternalProviderLaunch,
    deadline: impl FnOnce(Duration) -> Deadline,
) -> Result<ClaudeLaunchIdentity, ClaudeLaunchUnavailable> {
    if !launch.arguments.is_empty() {
        return Err(ClaudeLaunchUnavailable::UnsupportedArguments);
    }
    let path = launch
        .environment
        .iter()
        .rev()
        .find(|(name, _)| name == "PATH")
        .map_or_else(
            || std::env::var_os("PATH").unwrap_or_default(),
            |(_, value)| OsString::from(value),
        );
    let configured = resolve_executable(&launch.executable, &path)
        .ok_or(ClaudeLaunchUnavailable::ExecutableUnavailable)?;
    let entry = official_entry(&configured)?;
    let (package, manifest) = package_manifest(&entry)?;
    if manifest.name != CLAUDE_ACP_PACKAGE_NAME
        || manifest.version != QUALIFIED_CLAUDE_ACP_VERSION
        || manifest
            .bin
            .as_ref()
            .and_then(|bin| bin.get("claude-agent-acp"))
            .and_then(serde_json::Value::as_str)
            != Some("dist/index.js")
        || manifest
            .exports
            .as_ref()
            .and_then(|exports| exports.pointer("/./import"))
            .and_then(serde_json::Value::as_str)
            != Some("./dist/lib.js")
        || std::fs::canonicalize(package.join("dist/index.js"))
            .ok()
            .as_ref()
            != Some(&entry)
    {
        return Err(ClaudeLaunchUnavailable::UnqualifiedPackage);
    }
    let library = std::fs::canonicalize(package.join("dist/lib.js"))
        .map_err(|_| ClaudeLaunchUnavailable::UnqualifiedPackage)?;
    let serve = std::fs::canonicalize(package.join("dist/serve.js"))
        .map_err(|_| ClaudeLaunchUnavailable::UnqualifiedPackage)?;
    // Multicall shims such as mise select Node by the invoked command name.
    let node = resolve_command(Path::new("node"), &path)
        .ok_or(ClaudeLaunchUnavailable::NodeUnavailable)?;
    let mut command = Command::new(&node);
    command
        .args(["--input-type=module", "--eval", QUALIFY_IMPORTS, "--"])
        .arg(&library)
        .arg(&serve)
        .arg(QUALIFIED_CLAUDE_SDK_VERSION)
        .envs(launch.environment.iter().map(|(key, value)| (key, value)))
        .kill_on_drop(true);
    let output = tokio::select! {
        biased;
        output = command.output() => output.map_err(|_| ClaudeLaunchUnavailable::NodeUnavailable)?,
        () = deadline(Duration::from_secs(5)) => return Err(ClaudeLaunchUnavailable::PublicApiUnavailable),
    };
    if !output.status.success() {
        return Err(ClaudeLaunchUnavailable::PublicApiUnavailable);
    }
    let imports: QualifiedImports = serde_json::from_slice(&output.stdout)
        .map_err(|_| ClaudeLaunchUnavailable::PublicApiUnavailable)?;
    Ok(ClaudeLaunchIdentity {
        library,
        serve,
        protocol: imports.protocol,
        sdk: imports.sdk,
        node,
        node_version: imports.node_version,
    })
}

fn resolve_command(executable: &Path, path: &std::ffi::OsStr) -> Option<PathBuf> {
    if executable.components().count() > 1 {
        return std::fs::metadata(executable)
            .is_ok_and(|meta| meta.is_file())
            .then(|| executable.to_path_buf());
    }
    std::env::split_paths(path)
        .map(|directory| directory.join(executable))
        .find(|candidate| std::fs::metadata(candidate).is_ok_and(|meta| meta.is_file()))
}

fn resolve_executable(executable: &Path, path: &std::ffi::OsStr) -> Option<PathBuf> {
    if executable.components().count() > 1 {
        return std::fs::canonicalize(executable)
            .ok()
            .filter(|path| path.is_file());
    }
    std::env::split_paths(path).find_map(|directory| {
        std::fs::canonicalize(directory.join(executable))
            .ok()
            .filter(|path| path.is_file())
    })
}

fn official_entry(executable: &Path) -> Result<PathBuf, ClaudeLaunchUnavailable> {
    if executable
        .file_name()
        .is_some_and(|name| name == "index.js")
    {
        return Ok(executable.to_path_buf());
    }
    let shim = std::fs::read_to_string(executable)
        .map_err(|_| ClaudeLaunchUnavailable::UnrecognizedShim)?;
    let targets = shim
        .lines()
        .filter_map(|line| line.strip_prefix("# cmd-shim-target="))
        .collect::<Vec<_>>();
    let [target] = targets.as_slice() else {
        return Err(ClaudeLaunchUnavailable::UnrecognizedShim);
    };
    if target.is_empty() {
        return Err(ClaudeLaunchUnavailable::UnrecognizedShim);
    }
    // A global pnpm shim names its entry absolutely; a project's
    // `node_modules/.bin` shim names it relative to the shim's own folder,
    // as the shim script itself resolves it.
    let target = Path::new(target);
    let entry = if target.is_absolute() {
        target.to_path_buf()
    } else {
        executable
            .parent()
            .ok_or(ClaudeLaunchUnavailable::UnrecognizedShim)?
            .join(target)
    };
    std::fs::canonicalize(entry).map_err(|_| ClaudeLaunchUnavailable::UnqualifiedPackage)
}

/// The package folder that holds `entry` (`<package>/dist/index.js`) and its
/// parsed `package.json`.
fn package_manifest(entry: &Path) -> Result<(&Path, PackageManifest), ClaudeLaunchUnavailable> {
    let package = entry
        .parent()
        .and_then(Path::parent)
        .ok_or(ClaudeLaunchUnavailable::UnqualifiedPackage)?;
    let manifest = serde_json::from_slice(
        &std::fs::read(package.join("package.json"))
            .map_err(|_| ClaudeLaunchUnavailable::UnqualifiedPackage)?,
    )
    .map_err(|_| ClaudeLaunchUnavailable::UnqualifiedPackage)?;
    Ok((package, manifest))
}

/// The installed `claude-agent-acp` package version behind `executable` (its
/// `dist/index.js`, a symlink to it, or a pnpm shim naming it), read from
/// the package's `package.json` without running anything. `None` when the
/// executable is not that package.
#[must_use]
pub fn inspect_claude_acp_package_version(executable: &Path) -> Option<String> {
    let executable = std::fs::canonicalize(executable).ok()?;
    let entry = official_entry(&executable).ok()?;
    let (_, manifest) = package_manifest(&entry).ok()?;
    (manifest.name == CLAUDE_ACP_PACKAGE_NAME).then_some(manifest.version)
}

const QUALIFY_IMPORTS: &str = r#"
import fs from 'node:fs';
import path from 'node:path';
import {createRequire} from 'node:module';
import {pathToFileURL} from 'node:url';
const library = fs.realpathSync(process.argv[1]);
const serve = fs.realpathSync(process.argv[2]);
const peer = createRequire(pathToFileURL(serve));
const sdk = fs.realpathSync(peer.resolve('@anthropic-ai/claude-agent-sdk'));
const protocol = fs.realpathSync(peer.resolve('@agentclientprotocol/sdk/experimental/v2'));
let directory = path.dirname(sdk);
let qualified = false;
while (directory !== path.dirname(directory)) {
  const manifest = path.join(directory, 'package.json');
  if (fs.existsSync(manifest)) {
    const value = JSON.parse(fs.readFileSync(manifest, 'utf8'));
    if (value.name === '@anthropic-ai/claude-agent-sdk') { qualified = value.version === process.argv[3]; break; }
  }
  directory = path.dirname(directory);
}
if (!qualified || Number(process.versions.node.split('.')[0]) < 22) process.exit(2);
const official = await import(pathToFileURL(library).href);
const router = await import(pathToFileURL(serve).href);
const stream = await import(pathToFileURL(protocol).href);
const agentSdk = await import(pathToFileURL(sdk).href);
if (typeof official.serveAcp !== 'function' || typeof router.acpProtocolRouter !== 'function' ||
    typeof stream.ndJsonStream !== 'function' || typeof agentSdk.resolveSettings !== 'function') process.exit(3);
process.stdout.write(JSON.stringify({sdk, protocol, node_version:process.versions.node}));
"#;
