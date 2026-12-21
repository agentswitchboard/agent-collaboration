//! Read-only images of every owning store under a Tokio Central fixture root,
//! and their comparison across two copies of the same root.
//!
//! An image is the `.dump` of one SQLite owner taken by a separate `sqlite3`
//! process with `PRAGMA query_only = ON`: the first logical SQLite snapshot,
//! taken before any Central code opens, migrates, recovers or retries against
//! the store. It does not claim the file and WAL bytes stay untouched: `sqlite3`
//! itself may checkpoint or recover the WAL when it opens them.
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use collaboration_central_conformance::ConformanceResult as Result;

/// Owner file (relative to the host root) to its whole-store image.
pub(super) type StoreImages = BTreeMap<String, String>;

const LINK_ADMISSION_ROW: &str = "INSERT INTO login_used_client_link_jtis VALUES";

/// The fleet registry lives directly under the modern root. A copy without it
/// cannot reopen its stamped organization, even before a writer starts.
pub(super) const OWNER_DIRECTORIES: [&str; 3] = ["", "central", "workspace-stores"];

/// The entries of one owner directory. Only an absent directory is empty (a
/// Workspace store is opened lazily, so a root may have none yet); any other
/// failure to enumerate it is an error, never a silently smaller owner set.
pub(super) fn owner_directory_entries(
    root: &Path,
    directory: &str,
) -> Result<Option<std::fs::ReadDir>> {
    match std::fs::read_dir(root.join("modern").join(directory)) {
        Ok(entries) => Ok(Some(entries)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => {
            Err(format!("enumerating {directory} under {}: {error}", root.display()).into())
        }
    }
}

/// The fleet registry, Central organization and Workspace owners under `root`.
pub(super) fn owner_images(root: &Path) -> Result<StoreImages> {
    let mut images = BTreeMap::new();
    for directory in OWNER_DIRECTORIES {
        let Some(entries) = owner_directory_entries(root, directory)? else {
            continue;
        };
        for entry in entries {
            let file = entry?.path();
            if file.extension().and_then(|extension| extension.to_str()) == Some("sqlite") {
                let name = file
                    .file_name()
                    .ok_or("owner file name")?
                    .to_string_lossy()
                    .into_owned();
                let relative = Path::new(directory).join(name);
                images.insert(
                    relative.to_string_lossy().into_owned(),
                    whole_store_image(&file)?,
                );
            }
        }
    }
    if !images.keys().any(|owner| owner.starts_with("central/")) {
        return Err(format!("{} holds no Central owner", root.display()).into());
    }
    Ok(images)
}

fn whole_store_image(database: &Path) -> Result<String> {
    let output = std::process::Command::new("sqlite3")
        .arg("-batch")
        .arg("-cmd")
        .arg(".timeout 5000")
        .arg("-cmd")
        .arg("PRAGMA query_only = ON;")
        .arg(database)
        .arg(".dump")
        .output()?;
    if !output.status.success() {
        return Err(format!(
            "read-only sqlite3 image failed: {}",
            String::from_utf8_lossy(&output.stderr)
        )
        .into());
    }
    complete_dump(database, String::from_utf8(output.stdout)?)
}

/// `sqlite3` can exit 0 after printing an error (`ERROR:` or its
/// `/**** ERROR:` banner) and `ROLLBACK;`. Only a dump with no error line whose
/// last non-empty line is exactly `COMMIT;` is a whole image.
fn complete_dump(database: &Path, image: String) -> Result<String> {
    let failed = image
        .lines()
        .any(|line| line.starts_with("ERROR:") || line.starts_with("/**** ERROR:"));
    let committed = image.lines().map(str::trim).rfind(|line| !line.is_empty()) == Some("COMMIT;");
    if failed || !committed {
        return Err(format!(
            "sqlite3 printed an incomplete or failed dump of {}:\n{image}",
            database.display()
        )
        .into());
    }
    Ok(image)
}

/// One owner's image, by its file under the host root.
pub(super) fn owner<'images>(images: &'images StoreImages, file: &str) -> Result<&'images str> {
    images
        .get(file)
        .map(String::as_str)
        .ok_or_else(|| format!("no image of {file}").into())
}

/// Every UUID already present in an image set; anything else was minted later.
pub(super) fn known_ids(images: &StoreImages) -> BTreeSet<String> {
    images
        .values()
        .flat_map(|image| uuid_runs(image).map(str::to_owned))
        .filter(|run| uuid::Uuid::parse_str(run).is_ok())
        .collect()
}

/// An image set comparable with one taken from another copy of the same root.
///
/// Each copy mints its own identities: the host's identity source is a UUIDv7
/// context with random counter bits. Only UUIDv7s absent from the shared
/// pre-image are renamed, by order of first appearance across the sorted
/// owners, so links between new rows stay checked; every other byte is kept.
/// Lines are then sorted, because SQLite dumps a UUID-keyed table in key
/// order, which places the new rows among the old ones by their random bits.
/// A new identity that is not a UUIDv7 is left as it is and fails the
/// comparison.
pub(super) fn comparable(images: &StoreImages, known: &BTreeSet<String>) -> StoreImages {
    let mut renamed = BTreeMap::<String, String>::new();
    images
        .iter()
        .map(|(file, image)| {
            let mut output = String::with_capacity(image.len());
            let mut rest = image.as_str();
            for run in uuid_runs(image) {
                let minted = uuid::Uuid::parse_str(run)
                    .is_ok_and(|id| id.get_version_num() == 7 && !known.contains(run));
                if !minted {
                    continue;
                }
                let Some((before, after)) = rest.split_once(run) else {
                    continue;
                };
                let next = renamed.len();
                let name = renamed
                    .entry(run.to_owned())
                    .or_insert_with(|| format!("<minted {next}>"));
                output.push_str(before);
                output.push_str(name);
                rest = after;
            }
            output.push_str(rest);
            let mut lines: Vec<_> = output.lines().collect();
            lines.sort_unstable();
            (file.clone(), lines.join("\n"))
        })
        .collect()
}

/// Maximal runs of hexadecimal digits and hyphens that are 36 characters long.
fn uuid_runs(image: &str) -> impl Iterator<Item = &str> {
    image
        .split(|character: char| !(character.is_ascii_hexdigit() || character == '-'))
        .filter(|run| run.len() == 36)
}

/// Signed-in link connections Central admitted: each one records its bearer's
/// `jti` once, so a replayed bearer is refused.
pub(super) fn link_admissions(images: &StoreImages) -> usize {
    images
        .values()
        .flat_map(|image| image.lines())
        .filter(|line| line.starts_with(LINK_ADMISSION_ROW))
        .count()
}

/// The images without the link-admission ledger: what a writer owns, apart
/// from the sign-in record of the connection that carried its command.
pub(super) fn without_link_admissions(images: &StoreImages) -> StoreImages {
    images
        .iter()
        .map(|(file, image)| {
            let kept: Vec<_> = image
                .lines()
                .filter(|line| !line.starts_with(LINK_ADMISSION_ROW))
                .collect();
            (file.clone(), kept.join("\n"))
        })
        .collect()
}

/// The lines present in only one image of each owner, for a failure message.
pub(super) fn difference(expected: &StoreImages, observed: &StoreImages) -> String {
    let owners: BTreeSet<_> = expected.keys().chain(observed.keys()).collect();
    let mut report = Vec::new();
    for file in owners {
        let expected = expected.get(file).map_or("", String::as_str);
        let observed = observed.get(file).map_or("", String::as_str);
        let expected_lines: BTreeSet<_> = expected.lines().collect();
        let observed_lines: BTreeSet<_> = observed.lines().collect();
        for line in expected_lines.difference(&observed_lines) {
            report.push(format!("{file} - {line}"));
        }
        for line in observed_lines.difference(&expected_lines) {
            report.push(format!("{file} + {line}"));
        }
    }
    if report.is_empty() {
        "same lines with a different multiplicity or order".to_owned()
    } else {
        report.join("\n")
    }
}
