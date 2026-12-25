//! The `providers` section of `settings.jsonc`: owner-edited provider defaults.
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The owner's default work roots (D1 R18): every worktree, the two log
/// repositories, the toolchain caches, system temp and all of /tmp/agents/.
const DEFAULT_WORK_ROOTS: &[&str] = &[
    "~/code/projects",
    "~/dev/memory-logs",
    "~/dev/session-logs",
    "~/.cargo",
    "~/.rustup",
    "~/Library/Caches",
    "~/.cache",
    "~/Library/pnpm",
    SYSTEM_TEMP,
    "/tmp/agents",
];
/// How the settings file names the system temp folder.
const SYSTEM_TEMP: &str = "$TMPDIR";

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderConfigurationEntry {
    pub enabled: bool,
    pub executable: Option<PathBuf>,
    pub arguments: Vec<String>,
    /// Keep this provider's prompt cache warm while a session is idle (D1 R16).
    /// Absent means the default. Any entry may carry it; Central's policy
    /// decides what applies to a managed session.
    #[serde(default, rename = "cacheWarm", skip_serializing_if = "Option::is_none")]
    pub cache_warm: Option<CacheWarmSetting>,
}

pub use switchboard_harness_controller::CacheWarmSetting;

impl ProviderConfigurationEntry {
    /// The setting this Claude entry runs with: what it says, or Claude's default.
    #[must_use]
    pub fn effective_cache_warm(&self) -> CacheWarmSetting {
        self.cache_warm.unwrap_or(CacheWarmSetting::CLAUDE_DEFAULT)
    }

    /// The setting this Antigravity entry runs with: what it says, or
    /// Antigravity's default.
    #[must_use]
    pub fn effective_antigravity_cache_warm(&self) -> CacheWarmSetting {
        self.cache_warm
            .unwrap_or(CacheWarmSetting::ANTIGRAVITY_DEFAULT)
    }
}

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) struct RawAgent(pub(crate) serde_json::Value);

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub(crate) enum CustomEntries {
    Agents(std::collections::BTreeMap<String, RawAgent>),
    Malformed(RawAgent),
}

impl Default for CustomEntries {
    fn default() -> Self {
        Self::Agents(Default::default())
    }
}

impl CustomEntries {
    fn is_empty(&self) -> bool {
        matches!(self,Self::Agents(entries) if entries.is_empty())
    }
}

impl std::fmt::Debug for RawAgent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[custom agent settings redacted]")
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderConfigurationEntries {
    #[serde(
        default,
        rename = "harnessAccountsV2",
        skip_serializing_if = "std::ops::Not::not"
    )]
    harness_accounts_v2: bool,
    version: u8,
    providers: ProviderEntries,
    #[serde(default, skip_serializing_if = "CustomEntries::is_empty")]
    pub(crate) custom: CustomEntries,
    /// Where a session the Router starts in auto works without asking, on
    /// top of the agent's own global settings (D1 R18). `~/` names a folder
    /// under the owner's home and `$TMPDIR` the system temp folder; any other
    /// entry is an absolute path. A file written before this list existed
    /// gets the defaults.
    #[serde(default = "default_work_roots", rename = "workRoots")]
    work_roots: Vec<String>,
    /// Additional work roots appended to `workRoots` without replacing the
    /// defaults. Same path syntax as `workRoots` (`~/`, `$TMPDIR`, or absolute).
    #[serde(
        default,
        rename = "extraWorkRoots",
        skip_serializing_if = "Vec::is_empty"
    )]
    extra_work_roots: Vec<String>,
}

fn default_work_roots() -> Vec<String> {
    DEFAULT_WORK_ROOTS
        .iter()
        .map(|root| (*root).to_owned())
        .collect()
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProviderEntries {
    claude: ProviderConfigurationEntry,
    cursor: ProviderConfigurationEntry,
    /// Opt-in: absent means the Host starts no Antigravity endpoint. With no
    /// executable it runs `agy`, normally with the arguments `["acp"]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    antigravity: Option<ProviderConfigurationEntry>,
}

impl ProviderConfigurationEntries {
    #[must_use]
    pub const fn custom_error(&self) -> Option<&'static str> {
        match self.custom {
            CustomEntries::Agents(_) => None,
            CustomEntries::Malformed(_) => Some("custom must be an object"),
        }
    }

    #[must_use]
    pub const fn harness_accounts_v2(&self) -> bool {
        self.harness_accounts_v2
    }
    #[must_use]
    pub fn claude(&self) -> &ProviderConfigurationEntry {
        &self.providers.claude
    }

    #[must_use]
    pub fn cursor(&self) -> &ProviderConfigurationEntry {
        &self.providers.cursor
    }

    /// The Antigravity entry, when the owner opted in to one.
    #[must_use]
    pub fn antigravity(&self) -> Option<&ProviderConfigurationEntry> {
        self.providers.antigravity.as_ref()
    }

    /// The work roots as absolute paths, with `~/` under `home` and
    /// `$TMPDIR` as `system_temp`: `workRoots` then `extraWorkRoots`, once each.
    #[must_use]
    pub fn work_roots(&self, home: &Path, system_temp: &Path) -> Vec<PathBuf> {
        let mut roots = Vec::new();
        for root in self
            .work_roots
            .iter()
            .chain(&self.extra_work_roots)
            .filter_map(|root| expand_work_root(root, home, system_temp))
        {
            if !roots.contains(&root) {
                roots.push(root);
            }
        }
        roots
    }

    /// Accepts only the section version this Router understands.
    pub(crate) fn validated(self) -> Result<Self, String> {
        if self.version != 1 {
            return Err(format!("unsupported version {} (expected 1)", self.version));
        }
        if let Some(root) = self
            .work_roots
            .iter()
            .find(|root| expand_work_root(root, Path::new("/"), Path::new("/")).is_none())
        {
            return Err(format!(
                "\"workRoots\" entry {root:?} must be an absolute path, start with \"~/\", or start with \"$TMPDIR\""
            ));
        }
        if let Some(root) = self
            .extra_work_roots
            .iter()
            .find(|root| expand_work_root(root, Path::new("/"), Path::new("/")).is_none())
        {
            return Err(format!(
                "\"extraWorkRoots\" entry {root:?} must be an absolute path, start with \"~/\", or start with \"$TMPDIR\""
            ));
        }
        let entries = [
            ("claude", Some(&self.providers.claude)),
            ("cursor", Some(&self.providers.cursor)),
            ("antigravity", self.providers.antigravity.as_ref()),
        ];
        for (name, entry) in entries {
            if let Some(setting) = entry.and_then(|entry| entry.cache_warm.as_ref()) {
                if setting.every_minutes == 0 {
                    return Err(format!(
                        "{name} \"cacheWarm\" \"everyMinutes\" must be at least 1"
                    ));
                }
                if setting.for_hours == 0 {
                    return Err(format!(
                        "{name} \"cacheWarm\" \"forHours\" must be at least 1"
                    ));
                }
            }
        }
        Ok(self)
    }
}

impl Default for ProviderConfigurationEntries {
    fn default() -> Self {
        Self {
            harness_accounts_v2: false,
            version: 1,
            custom: Default::default(),
            providers: ProviderEntries {
                claude: ProviderConfigurationEntry {
                    enabled: true,
                    executable: None,
                    arguments: Vec::new(),
                    cache_warm: None,
                },
                cursor: ProviderConfigurationEntry {
                    enabled: true,
                    executable: None,
                    arguments: vec!["acp".to_owned()],
                    cache_warm: None,
                },
                antigravity: None,
            },
            work_roots: default_work_roots(),
            extra_work_roots: Vec::new(),
        }
    }
}

/// One work-root entry as an absolute path; `None` when it is neither
/// absolute nor under `~/` or `$TMPDIR`.
fn expand_work_root(root: &str, home: &Path, system_temp: &Path) -> Option<PathBuf> {
    if let Some(rest) = root.strip_prefix("~/") {
        return Some(home.join(rest));
    }
    if root == SYSTEM_TEMP {
        return Some(system_temp.to_path_buf());
    }
    if let Some(rest) = root.strip_prefix("$TMPDIR/") {
        return Some(system_temp.join(rest));
    }
    Path::new(root).is_absolute().then(|| PathBuf::from(root))
}

#[cfg(test)]
#[path = "provider_settings_section_test.rs"]
mod tests;
