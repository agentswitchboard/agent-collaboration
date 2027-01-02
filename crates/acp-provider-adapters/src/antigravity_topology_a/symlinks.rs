use super::{
    HISTORY, Path, PathBuf, TOPOLOGY_A_SHARED_ENTRIES, TopologyAError, create_tree, fs, io,
    metadata, new_file, regular,
};
use TopologyAError as Error;
use std::os::unix::fs::symlink;
#[derive(Default, Debug)]
pub struct TopologyASymlinkReport {
    pub created: usize,
    pub replaced_empty: usize,
    pub already_linked: usize,
}
pub fn canonical_destination(path: &Path) -> Result<PathBuf, Error> {
    let normalized: PathBuf = path.components().collect();
    let path = normalized.as_path();
    if !path.is_absolute()
        || path
            .components()
            .any(|p| p == std::path::Component::ParentDir)
    {
        return Err(Error::UnsafeEntry(path.into()));
    }
    for ancestor in path.ancestors() {
        if let Some(m) = metadata(ancestor)? {
            if (ancestor == path && !m.is_dir()) || !ancestor.is_dir() {
                return Err(Error::UnsafeEntry(ancestor.into()));
            }
            if ancestor == path {
                return Ok(ancestor.canonicalize()?);
            }
            return Ok(ancestor
                .canonicalize()?
                .join(path.strip_prefix(ancestor).map_err(io::Error::other)?));
        }
    }
    Err(Error::UnsafeEntry(path.into()))
}
pub(super) fn roots(home: &Path, shared: &Path) -> Result<(PathBuf, PathBuf), Error> {
    let gemini = home.join(".gemini");
    canonical_destination(home)?;
    canonical_destination(&gemini)?;
    let source = canonical_destination(&gemini.join("antigravity-cli"))?;
    let target = canonical_destination(shared)?;
    if source == target {
        return Err(Error::SameAsSharedTarget);
    }
    if source.starts_with(&target) || target.starts_with(&source) {
        return Err(Error::UnsafeEntry(target));
    }
    Ok((source, target))
}
// agy can move either side of this one entry into its sibling config directory.
pub(super) fn skills_destination(source: &Path, shared: &Path) -> Result<PathBuf, Error> {
    let dest = shared.join("skills");
    let src = source.join("skills");
    let shared_meta = metadata(&dest)?;
    let config = shared
        .parent()
        .ok_or_else(|| Error::UnsafeEntry(shared.into()))?
        .join("config/skills");
    let config = if metadata(&config)?.is_some_and(|m| m.is_dir()) {
        Some(canonical_destination(&config)?)
    } else {
        None
    };
    let source_link = metadata(&src)?.is_some_and(|m| m.is_symlink());
    let effective = match shared_meta {
        Some(m) if m.is_dir() => dest.clone(),
        Some(m) if m.is_symlink() => config
            .clone()
            .filter(|expected| dest.canonicalize().is_ok_and(|p| p == *expected))
            .ok_or_else(|| Error::UnsafeEntry(dest.clone()))?,
        Some(_) => return Err(Error::UnsafeEntry(dest)),
        None => config.clone().unwrap_or_else(|| dest.clone()),
    };
    let mut selected = effective;
    if source_link {
        let actual = src
            .canonicalize()
            .map_err(|_| Error::ConflictingSymlink { path: src.clone() })?;
        if actual != selected {
            if Some(&actual) != config.as_ref() || selected != dest {
                return Err(Error::ConflictingSymlink { path: src });
            }
            if actual.starts_with(source) || source.starts_with(&actual) {
                return Err(Error::UnsafeEntry(actual));
            }
            if fs::read_dir(&dest)?.next().transpose()?.is_some() {
                return Err(Error::UnmigratedExistingData { entries: vec![src] });
            }
            selected = actual;
        }
    }
    if selected.starts_with(source) || source.starts_with(&selected) {
        return Err(Error::UnsafeEntry(selected));
    }
    Ok(selected)
}
pub(super) fn matching(path: &Path, target: &Path) -> Result<(), Error> {
    if fs::read_link(path)? == target || path.canonicalize().is_ok_and(|p| p == target) {
        Ok(())
    } else {
        Err(Error::ConflictingSymlink { path: path.into() })
    }
}
fn ensure_target(path: &Path, file: bool) -> Result<(), Error> {
    if metadata(path)?.is_none() {
        let result = if file {
            new_file(path).map(drop)
        } else {
            create_tree(path)
        };
        if let Err(e) = result
            && e.kind() != io::ErrorKind::AlreadyExists
        {
            return Err(e.into());
        }
    }
    let m = fs::symlink_metadata(path)?;
    if if file { regular(&m) } else { m.is_dir() } {
        Ok(())
    } else {
        Err(Error::UnsafeEntry(path.into()))
    }
}
struct ProvisioningPlan {
    source: PathBuf,
    target: PathBuf,
    skills: PathBuf,
    report: TopologyASymlinkReport,
    changes: Vec<(PathBuf, PathBuf, Option<bool>)>,
}

fn inspect_profile(home: &Path, shared: &Path) -> Result<ProvisioningPlan, Error> {
    let (source, target) = roots(home, shared)?;
    // Split skills block provisioning, but every other link still needs inspection.
    let (skills, mut entries) = match skills_destination(&source, &target) {
        Ok(path) => (Some(path), Vec::new()),
        Err(Error::UnmigratedExistingData { entries }) => (None, entries),
        Err(error) => return Err(error),
    };
    let mut report = TopologyASymlinkReport::default();
    let mut changes = vec![];
    for name in TOPOLOGY_A_SHARED_ENTRIES {
        let path = source.join(name);
        let dest = target.join(name);
        match metadata(&path)? {
            None => changes.push((path, dest, None)),
            Some(m) if m.is_symlink() => {
                if name == "skills" {
                    let Some(expected) = &skills else {
                        continue;
                    };
                    matching(&path, expected)?;
                } else {
                    matching(&path, &dest)?;
                }
                report.already_linked += 1;
            }
            Some(m)
                if m.is_dir()
                    && name != HISTORY
                    && fs::read_dir(&path)?.next().transpose()?.is_none() =>
            {
                changes.push((path, dest, Some(false)))
            }
            Some(m) if regular(&m) && name == HISTORY && m.len() == 0 => {
                changes.push((path, dest, Some(true)))
            }
            Some(m) if m.is_dir() || m.is_file() => entries.push(path),
            _ => return Err(Error::UnsafeEntry(path)),
        }
    }
    let Some(skills) = skills.filter(|_| entries.is_empty()) else {
        return Err(Error::UnmigratedExistingData { entries });
    };
    Ok(ProvisioningPlan {
        source,
        target,
        skills,
        report,
        changes,
    })
}

pub fn any_profile_has_unmigrated_data<'a>(
    homes: impl IntoIterator<Item = &'a Path>,
    shared: &Path,
) -> bool {
    homes.into_iter().any(|home| {
        matches!(
            inspect_profile(home, shared),
            Err(Error::UnmigratedExistingData { .. })
        )
    })
}

pub fn verify_profile_topology_a_safety(home: &Path, shared: &Path) -> Result<(), Error> {
    match inspect_profile(home, shared) {
        Ok(_) | Err(Error::UnmigratedExistingData { .. } | Error::SameAsSharedTarget) => Ok(()),
        Err(error) => Err(error),
    }
}

pub fn ensure_profile_topology_a_symlinks(
    home: &Path,
    shared: &Path,
) -> Result<TopologyASymlinkReport, Error> {
    let ProvisioningPlan {
        source,
        target,
        skills,
        mut report,
        changes,
    } = inspect_profile(home, shared)?;
    create_tree(&source)?;
    ensure_target(&target, false)?;
    for name in TOPOLOGY_A_SHARED_ENTRIES {
        let path = target.join(name);
        if name == "skills" && skills != path {
            if metadata(&path)?.is_some_and(|m| m.is_dir()) {
                fs::remove_dir(&path)?;
            }
            if metadata(&path)?.is_none() {
                symlink(&skills, &path)?;
            }
            if path.canonicalize()? != skills {
                return Err(Error::UnsafeEntry(path));
            }
        } else {
            ensure_target(&path, name == HISTORY)?;
        }
    }
    let mut linked = Vec::new();
    let mut removed = Vec::new();
    let result = (|| -> Result<(), Error> {
        for (path, dest, replace) in &changes {
            if let Some(file) = replace {
                if *file {
                    let m = fs::symlink_metadata(path)?;
                    if !regular(&m) || m.len() != 0 {
                        return Err(Error::UnsafeEntry(path.clone()));
                    }
                    fs::remove_file(path)?;
                } else {
                    fs::remove_dir(path)?;
                }
                removed.push((path, *file));
                report.replaced_empty += 1;
            } else {
                report.created += 1;
            }
            symlink(dest, path)?;
            linked.push((path, dest));
        }
        Ok(())
    })();
    if let Err(e) = result {
        for (path, dest) in linked.into_iter().rev() {
            if fs::read_link(path)? == *dest {
                fs::remove_file(path)?;
            }
        }
        for (path, file) in removed {
            ensure_target(path, file)?;
        }
        return Err(e);
    }
    Ok(report)
}
#[cfg(test)]
#[path = "symlinks_test.rs"]
mod tests;
