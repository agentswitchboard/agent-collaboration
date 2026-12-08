//! Read-only images of every Durable Object SQLite owner under a Workerd
//! persistence directory, and their comparison across two copies of it.
//!
//! An image is the `.dump` of one owner file taken by a separate `sqlite3`
//! process with `PRAGMA query_only = ON`. A first read is taken with no workerd
//! running: the first logical SQLite snapshot before any product reopen,
//! migration, recovery or retry. It does not claim the file and WAL bytes stay
//! untouched; `sqlite3` itself may checkpoint or recover the WAL.
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use collaboration_central_conformance::ConformanceResult as Result;

/// Owner file (relative to the persistence directory) to its whole-store image.
pub(super) type StoreImages = BTreeMap<String, String>;

const LINK_ADMISSION_ROW: &str = "INSERT INTO login_used_client_link_jtis VALUES";

/// Miniflare's own bookkeeping file beside each class's object files.
const NAMESPACE_METADATA: &str = "metadata.sqlite";

/// Every Durable Object's SQLite file under `under`, at any depth. Miniflare
/// keeps one directory per class under `do/`, one file per object.
fn owner_files(under: &Path, files: &mut Vec<std::path::PathBuf>) -> Result<()> {
    for entry in std::fs::read_dir(under)? {
        let path = entry?.path();
        if path.is_dir() {
            owner_files(&path, files)?;
        } else if path.extension().and_then(|extension| extension.to_str()) == Some("sqlite")
            && path.file_name().and_then(|name| name.to_str()) != Some(NAMESPACE_METADATA)
        {
            files.push(path);
        }
    }
    Ok(())
}

/// The image of every Durable Object owner under `store`.
pub(super) fn owner_images(store: &Path) -> Result<StoreImages> {
    let mut files = Vec::new();
    owner_files(&store.join("do"), &mut files)?;
    let mut images = BTreeMap::new();
    for file in files {
        let name = file.strip_prefix(store)?.to_string_lossy().into_owned();
        images.insert(name, whole_store_image(&file)?);
    }
    if !images.keys().any(|owner| owner.contains("CentralObject")) {
        return Err(format!(
            "{} holds no Central owner: {:?}",
            store.display(),
            images.keys()
        )
        .into());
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
    let image = String::from_utf8(output.stdout)?;
    // `sqlite3` can exit 0 after printing an error (`ERROR:` or its
    // `/**** ERROR:` banner) and `ROLLBACK;`. Only a dump with no error line
    // whose last non-empty line is exactly `COMMIT;` is a whole image.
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

/// The one owner file of the Durable Object class `class`.
pub(super) fn class_owner(images: &StoreImages, class: &str) -> Result<String> {
    let mut owners = images.keys().filter(|file| file.contains(class));
    match (owners.next(), owners.next()) {
        (Some(file), None) => Ok(file.clone()),
        _ => Err(format!("expected one {class} owner among {:?}", images.keys()).into()),
    }
}

/// One owner's image, by its file under the persistence directory.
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

/// An image set comparable with one taken from another copy of the same store.
///
/// Each copy mints its own identities from UUIDv7 with random bits, so only
/// UUIDv7s absent from the shared pre-image are renamed, by order of first
/// appearance across the sorted owners; links between new rows stay checked
/// and every other byte is kept. Lines are then sorted, because SQLite dumps a
/// UUID-keyed table in key order, which places new rows among the old ones by
/// their random bits. A new identity that is not a UUIDv7 is left as it is and
/// fails the comparison.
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

/// A byte copy of a closed persistence directory, for an uncut control.
pub(super) fn copy_store(from: &Path, to: &Path) -> Result<()> {
    for entry in std::fs::read_dir(from)? {
        let path = entry?.path();
        let target = to.join(path.file_name().ok_or("store entry name")?);
        if path.is_dir() {
            std::fs::create_dir_all(&target)?;
            copy_store(&path, &target)?;
        } else {
            std::fs::copy(&path, &target)?;
        }
    }
    Ok(())
}
