//! What lies in a plugin's folder on disk: one SHA-512 digest and the space it takes.
use crate::{PluginError, plugin_reference::is_plain_file_name};
use aws_lc_rs::digest::{Context, SHA512};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::Read,
    os::unix::fs::PermissionsExt,
    path::Path,
};

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(try_from = "String", into = "String")]
pub struct FilesDigest(String);

impl FilesDigest {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for FilesDigest {
    type Error = PluginError;
    fn try_from(value: String) -> Result<Self, PluginError> {
        if crate::skill_projection::valid_skill_digest(&value) {
            Ok(Self(value))
        } else {
            Err(PluginError::invalid("not a SHA-512 digest"))
        }
    }
}

impl From<FilesDigest> for String {
    fn from(value: FilesDigest) -> Self {
        value.0
    }
}

/// Every field goes in with its length, so no two lists of fields give the same input.
pub(crate) struct FieldDigest(Context);

impl FieldDigest {
    pub(crate) fn new(domain: &str) -> Self {
        let mut digest = Self(Context::new(&SHA512));
        digest.field(domain.as_bytes());
        digest
    }

    pub(crate) fn field(&mut self, bytes: &[u8]) {
        self.length(bytes.len() as u64);
        self.0.update(bytes);
    }

    pub(crate) fn length(&mut self, length: u64) {
        self.0.update(&length.to_be_bytes());
    }

    pub(crate) fn finish(self) -> FilesDigest {
        FilesDigest(
            self.0
                .finish()
                .as_ref()
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect(),
        )
    }
}

pub(crate) struct FolderContents {
    pub(crate) digest: FilesDigest,
    pub(crate) bytes: u64,
}

/// Reads every file. A link, a device or an unreadable name makes the folder invalid.
pub(crate) fn read_folder_contents(root: &Path) -> Result<FolderContents, PluginError> {
    let mut digest = FieldDigest::new("switchboard.workspace-plugins.folder.v1");
    let mut bytes = 0;
    if !fs::symlink_metadata(root)?.is_dir() {
        return Err(PluginError::DamagedRecord);
    }
    add_folder(root, "", &mut digest, &mut bytes)?;
    Ok(FolderContents {
        digest: digest.finish(),
        bytes,
    })
}

fn add_folder(
    folder: &Path,
    relative: &str,
    digest: &mut FieldDigest,
    bytes: &mut u64,
) -> Result<(), PluginError> {
    let names = sorted_names(folder)?;
    digest.length(names.len() as u64);
    for name in names {
        let path = folder.join(&name);
        let relative = if relative.is_empty() {
            name
        } else {
            format!("{relative}/{name}")
        };
        let metadata = fs::symlink_metadata(&path)?;
        if metadata.is_dir() {
            digest.field(b"folder");
            digest.field(relative.as_bytes());
            add_folder(&path, &relative, digest, bytes)?;
        } else if metadata.is_file() {
            let executable = metadata.permissions().mode() & 0o100 != 0;
            digest.field(if executable { b"program" } else { b"file" });
            digest.field(relative.as_bytes());
            digest.length(metadata.len());
            *bytes += add_file(&path, digest)?;
        } else {
            return Err(PluginError::invalid(format!("{relative} is a link")));
        }
    }
    Ok(())
}

fn add_file(path: &Path, digest: &mut FieldDigest) -> Result<u64, PluginError> {
    let mut file = File::open(path)?;
    let mut chunk = vec![0; 64 * 1024];
    let mut total = 0;
    loop {
        let count = file.read(&mut chunk)?;
        let Some(read) = chunk.get(..count).filter(|read| !read.is_empty()) else {
            return Ok(total);
        };
        digest.0.update(read);
        total += read.len() as u64;
    }
}

pub(crate) fn sorted_names(folder: &Path) -> Result<Vec<String>, PluginError> {
    let mut names = Vec::new();
    for entry in fs::read_dir(folder)? {
        let name = entry?
            .file_name()
            .into_string()
            .ok()
            .filter(|name| is_plain_file_name(name))
            .ok_or_else(|| PluginError::invalid("a file name is not readable text"))?;
        names.push(name);
    }
    names.sort_unstable();
    Ok(names)
}
