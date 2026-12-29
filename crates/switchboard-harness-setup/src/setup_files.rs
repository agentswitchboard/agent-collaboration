//! Stage all edits before writing. The undo record contains user settings, so it is private.
use crate::SetupReport;
use crate::{
    PersonalSettings,
    setup_entries::{JsonHarness, edit_codex, edit_permissions, edit_servers},
};
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SetupAction {
    Show,
    Apply,
    Undo,
}

struct Edit {
    report: SetupReport,
    before: Option<Vec<u8>>,
    after: Option<Vec<u8>>,
}

impl Edit {
    fn read(path: PathBuf) -> io::Result<Self> {
        let before = read_optional(&path)?;
        Ok(Self {
            report: SetupReport {
                path,
                status: "unchanged",
                changes: vec![],
                conflicts: vec![],
            },
            after: before.clone(),
            before,
        })
    }
    fn changed(&self) -> bool {
        self.before != self.after
    }
    fn write(&self) -> io::Result<()> {
        let path = &self.report.path;
        if self.changed() {
            if let Some(bytes) = &self.after {
                atomic_write(path, bytes, false)?;
            } else {
                fs::remove_file(path)?;
            }
        }
        Ok(())
    }
    fn finish(mut self) -> SetupReport {
        self.report.status = if !self.report.conflicts.is_empty() {
            "conflict"
        } else if !self.changed() {
            "unchanged"
        } else if self.before.is_none() {
            "create"
        } else if self.after.is_none() {
            "remove"
        } else {
            "update"
        };
        self.report
    }
}

fn read_optional(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match path.symlink_metadata() {
        Ok(info) if info.is_file() => fs::read(path).map(Some),
        Ok(_) => Err(io::Error::other(format!(
            "Expected a regular settings file at {}",
            path.display()
        ))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn atomic_write(path: &Path, contents: &[u8], first: bool) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("Missing settings directory"))?;
    fs::create_dir_all(parent)?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.as_file()
            .set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    file.write_all(contents)?;
    file.as_file().sync_all()?;
    if first {
        file.persist_noclobber(path)
    } else {
        file.persist(path)
    }
    .map_err(|e| e.error)?;
    Ok(())
}

type Originals = BTreeMap<PathBuf, Option<Vec<u8>>>;

pub fn configure_tools(
    settings: &PersonalSettings,
    root: &Path,
    origin: &str,
    action: SetupAction,
) -> io::Result<Vec<SetupReport>> {
    let origin = origin.strip_suffix('/').unwrap_or(origin);
    if !origin.strip_prefix("http://").is_some_and(|host| {
        !host.contains('/')
            && host.rsplit_once(':').is_some_and(|(_, port)| {
                port.bytes().all(|b| b.is_ascii_digit())
                    && port.parse::<u16>().is_ok_and(|number| number > 0)
            })
    }) || !switchboard_harness_baseline::is_router_address_of_this_mac(&format!("{origin}/mcp"))
    {
        return Err(io::Error::other(
            "Expected a loopback HTTP Router origin with a port",
        ));
    }
    let manifest = root.join("setup-undo.json");
    let mut edits = [
        settings.claude_servers(),
        settings.claude_permissions(),
        settings.codex_config(),
        settings.antigravity_servers(),
        settings.antigravity_permissions(),
    ]
    .into_iter()
    .map(Edit::read)
    .collect::<io::Result<Vec<_>>>()?;
    let original = read_optional(&manifest)?
        .map(|bytes| serde_json::from_slice::<Originals>(&bytes))
        .transpose()?;
    if original.as_ref().is_some_and(|files| {
        files
            .keys()
            .any(|path| !edits.iter().any(|edit| edit.report.path == *path))
    }) {
        return Err(io::Error::other("Undo record belongs to a different home"));
    }
    if let (SetupAction::Undo, Some(files)) = (action, &original) {
        for edit in &mut edits {
            if let Some(before) = files.get(&edit.report.path) {
                edit.after.clone_from(before);
                edit.write()?;
            }
        }
        fs::remove_file(manifest)?;
    } else {
        let remove = action == SetupAction::Undo;
        let [claude, claude_rules, codex, agy, agy_rules] = edits.as_mut_slice() else {
            return Err(io::Error::other("Incomplete harness settings set"));
        };
        for (servers, rules, harness) in [
            (claude, claude_rules, JsonHarness::Claude),
            (agy, agy_rules, JsonHarness::Antigravity),
        ] {
            servers.after = edit_servers(
                servers.before.as_deref(),
                &mut servers.report,
                harness,
                origin,
                remove,
            )?;
            rules.after = edit_permissions(
                rules.before.as_deref(),
                &mut rules.report,
                harness,
                &servers.report.conflicts,
                remove,
            )?;
        }
        codex.after = edit_codex(codex.before.as_deref(), &mut codex.report, origin, remove)?;
        if action == SetupAction::Apply && edits.iter().any(Edit::changed) {
            if let Some(files) = original {
                if edits
                    .iter()
                    .any(|edit| edit.changed() && !files.contains_key(&edit.report.path))
                {
                    return Err(io::Error::other(
                        "Undo the existing setup before changing additional files",
                    ));
                }
            } else {
                let files: Originals = edits
                    .iter()
                    .filter(|edit| edit.changed())
                    .map(|edit| (edit.report.path.clone(), edit.before.clone()))
                    .collect();
                atomic_write(&manifest, &serde_json::to_vec(&files)?, true)?;
            }
        }
        if action != SetupAction::Show {
            for edit in &edits {
                edit.write()?;
            }
        }
    }
    Ok(edits.into_iter().map(Edit::finish).collect())
}
