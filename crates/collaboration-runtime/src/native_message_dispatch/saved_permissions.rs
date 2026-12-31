//! Only replay a saved policy that can be expressed by thread/resume and verified in its reply.
use codex_native_integration::StoredThreadResumeRecord;
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::Path;

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case", deny_unknown_fields)]
enum StoredSandbox {
    ReadOnly {
        #[serde(default)]
        network_access: bool,
    },
    WorkspaceWrite {
        writable_roots: Vec<String>,
        network_access: bool,
        exclude_tmpdir_env_var: bool,
        exclude_slash_tmp: bool,
    },
    #[serde(alias = "disabled")]
    DangerFullAccess {},
    Managed {
        file_system: FileSystem,
        network: Network,
    },
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum FileSystem {
    Restricted { entries: Vec<Value> },
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Network {
    Restricted,
    Enabled,
}

struct Workspace {
    roots: Vec<String>,
    network: bool,
    exclude_tmpdir: bool,
    exclude_tmp: bool,
}

enum Sandbox {
    ReadOnly,
    Workspace(Workspace),
    Full,
}

fn valid_root(root: &str) -> bool {
    Path::new(root).is_absolute()
        && !root.contains('\0')
        && !root.split('/').any(|part| matches!(part, "." | ".."))
}

impl StoredSandbox {
    fn project(self, cwd: &str) -> Option<Sandbox> {
        match self {
            Self::DangerFullAccess {} => Some(Sandbox::Full),
            Self::ReadOnly {
                network_access: false,
            } => Some(Sandbox::ReadOnly),
            Self::ReadOnly {
                network_access: true,
            } => None,
            Self::WorkspaceWrite {
                writable_roots,
                network_access,
                exclude_tmpdir_env_var,
                exclude_slash_tmp,
            } => writable_roots
                .iter()
                .all(|r| valid_root(r))
                .then_some(Sandbox::Workspace(Workspace {
                    roots: writable_roots,
                    network: network_access,
                    exclude_tmpdir: exclude_tmpdir_env_var,
                    exclude_tmp: exclude_slash_tmp,
                })),
            Self::Managed {
                file_system: FileSystem::Restricted { entries },
                network,
            } => managed_policy(cwd, &entries, matches!(network, Network::Enabled)),
        }
    }
}

fn special(kind: &str, access: &str) -> Value {
    json!({"path":{"type":"special","value":{"kind":kind}},"access":access})
}

// Codex 0.179 records expanded workspace rules. A custom restriction cannot
// be dropped just because the remaining roots resemble workspace-write.
fn managed_policy(cwd: &str, entries: &[Value], network: bool) -> Option<Sandbox> {
    let (root, remaining) = entries.split_first()?;
    if root != &special("root", "read") {
        return None;
    }
    if remaining.is_empty() {
        return (!network).then_some(Sandbox::ReadOnly);
    }
    let mut workspace = Workspace {
        roots: Vec::new(),
        network,
        exclude_tmpdir: true,
        exclude_tmp: true,
    };
    let mut writes_cwd = false;
    let mut guards = Vec::new();
    for entry in remaining {
        if entry == &special("tmpdir", "write") {
            workspace.exclude_tmpdir = false;
        } else if entry == &special("slash_tmp", "write") {
            workspace.exclude_tmp = false;
        } else {
            let path = entry.pointer("/path/path")?.as_str()?;
            if !valid_root(path) {
                return None;
            }
            if entry == &json!({"path":{"type":"path","path":path},"access":"write"}) {
                if path == cwd {
                    writes_cwd = true;
                } else if !workspace.roots.iter().any(|root| root == path) {
                    workspace.roots.push(path.into());
                }
            } else {
                guards.push(entry);
            }
        }
    }
    if !writes_cwd {
        return None;
    }
    for directory in std::iter::once(cwd).chain(workspace.roots.iter().map(String::as_str)) {
        for name in [".git", ".agents", ".codex", ".aws"] {
            let path = Path::new(directory).join(name);
            let guard = json!({"path":{"type":"path","path":path},"access":"read","missing_path_behavior":"skip"});
            // Codex repeats guards for overlapping roots. Require at least
            // one exact match and leave any other restriction for rejection.
            let before = guards.len();
            guards.retain(|entry| **entry != guard);
            if guards.len() == before {
                return None;
            }
        }
    }
    guards.is_empty().then_some(Sandbox::Workspace(workspace))
}

pub(super) struct SavedPermissions {
    pub params: Value,
    expected: Value,
}

impl SavedPermissions {
    pub fn parse(id: &str, record: StoredThreadResumeRecord) -> Option<Self> {
        let approval = record.approval_mode;
        if !matches!(approval.as_str(), "untrusted" | "on-request" | "never") {
            return None;
        }
        let cwd = record.cwd.filter(|cwd| valid_root(cwd))?;
        let policy = serde_json::from_str::<StoredSandbox>(&record.sandbox_policy)
            .ok()?
            .project(&cwd)?;
        let mut params = json!({"threadId":id,"approvalPolicy":approval,"cwd":cwd});
        let (mode, expected) = match policy {
            Sandbox::ReadOnly => (
                "read-only",
                json!({"type":"readOnly","networkAccess":false}),
            ),
            Sandbox::Full => ("danger-full-access", json!({"type":"dangerFullAccess"})),
            Sandbox::Workspace(w) => {
                params.as_object_mut()?.insert(
                    "config".into(),
                    json!({"sandbox_workspace_write":{
                    "writable_roots":w.roots,"network_access":w.network,
                    "exclude_tmpdir_env_var":w.exclude_tmpdir,"exclude_slash_tmp":w.exclude_tmp}}),
                );
                (
                    "workspace-write",
                    json!({"type":"workspaceWrite","writableRoots":w.roots,
                    "networkAccess":w.network,"excludeTmpdirEnvVar":w.exclude_tmpdir,"excludeSlashTmp":w.exclude_tmp}),
                )
            }
        };
        params
            .as_object_mut()?
            .insert("sandbox".into(), json!(mode));
        Some(Self { params, expected })
    }

    pub fn matches(&self, reply: &Value) -> bool {
        reply.get("approvalPolicy") == self.params.get("approvalPolicy")
            && reply.get("sandbox") == Some(&self.expected)
            && reply.get("cwd") == self.params.get("cwd")
    }
}

#[cfg(test)]
#[path = "saved_permissions_test.rs"]
mod tests;
