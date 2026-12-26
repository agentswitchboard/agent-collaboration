//! Looks files up through the disk itself, as the programs do. On a Mac `Hooks/Hooks.json`
//! is also `hooks/hooks.json`.
use super::unknown_form;
use crate::{PluginError, folder_contents::sorted_names, plugin_reference::is_plain_file_name};
use serde_json::{Map, Value};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

const MAX_DECLARATION_BYTES: u64 = 4 * 1024 * 1024;

pub(super) struct DeclaredFiles<'a> {
    root: &'a Path,
}

impl<'a> DeclaredFiles<'a> {
    pub(super) const fn new(root: &'a Path) -> Self {
        Self { root }
    }

    fn at(&self, path: &str) -> PathBuf {
        self.root.join(path)
    }

    pub(super) fn exists(&self, path: &str) -> Result<bool, PluginError> {
        match fs::symlink_metadata(self.at(path)) {
            Ok(_) => Ok(true),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                Ok(false)
            }
            Err(error) => Err(error.into()),
        }
    }

    pub(super) fn below(folder: &str, name: &str) -> String {
        if folder.is_empty() {
            name.to_owned()
        } else {
            format!("{folder}/{name}")
        }
    }

    /// Every folder of the plugin. The first is the plugin itself, as an empty path.
    pub(super) fn folders(&self) -> Result<Vec<String>, PluginError> {
        let mut folders = vec![String::new()];
        let mut at = 0;
        while let Some(folder) = folders.get(at).cloned() {
            at += 1;
            for name in sorted_names(&self.at(&folder))? {
                let path = Self::below(&folder, &name);
                if fs::symlink_metadata(self.at(&path))?.is_dir() {
                    folders.push(path);
                }
            }
        }
        Ok(folders)
    }

    /// The path itself if it is a file, or every Markdown file below it. Nothing if missing.
    pub(super) fn markdown_at(&self, path: &str) -> Result<Vec<String>, PluginError> {
        if !path.is_empty() && !self.exists(path)? {
            return Ok(Vec::new());
        }
        if !fs::symlink_metadata(self.at(path))?.is_dir() {
            return Ok(vec![path.to_owned()]);
        }
        let mut found = Vec::new();
        for name in sorted_names(&self.at(path))? {
            let below = Self::below(path, &name);
            if fs::symlink_metadata(self.at(&below))?.is_dir() {
                found.extend(self.markdown_at(&below)?);
            } else if name.to_ascii_lowercase().ends_with(".md") {
                found.push(below);
            }
        }
        Ok(found)
    }

    /// Bytes that are no UTF-8 are replaced, as the programs do. UTF-16 is not read.
    pub(super) fn read_text(&self, path: &str) -> Result<String, PluginError> {
        let bytes = self.read_bytes(path)?;
        if bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]) {
            return Err(unknown_form(path, "is not UTF-8 text"));
        }
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    pub(super) fn read(&self, path: &str) -> Result<Value, PluginError> {
        serde_json::from_slice(&self.read_bytes(path)?)
            .map_err(|_| unknown_form(path, "is not readable JSON"))
    }

    fn read_bytes(&self, path: &str) -> Result<Vec<u8>, PluginError> {
        let full = self.at(path);
        if !self.exists(path)? {
            return Err(unknown_form(path, "is named by the manifest but missing"));
        }
        let metadata = fs::symlink_metadata(&full)?;
        if !metadata.is_file() || metadata.len() > MAX_DECLARATION_BYTES {
            return Err(unknown_form(path, "is not a readable file"));
        }
        Ok(fs::read(full)?)
    }

    pub(super) fn read_object(&self, path: &str) -> Result<Map<String, Value>, PluginError> {
        match self.read(path)? {
            Value::Object(fields) => Ok(fields),
            Value::Null
            | Value::Bool(_)
            | Value::Number(_)
            | Value::String(_)
            | Value::Array(_) => Err(unknown_form(path, "is not a JSON object")),
        }
    }

    pub(super) fn read_object_if_present(
        &self,
        path: &str,
    ) -> Result<Option<Map<String, Value>>, PluginError> {
        self.exists(path)?
            .then(|| self.read_object(path))
            .transpose()
    }
}

/// A path in a manifest starts with `./` and stays inside the plugin.
pub(super) fn manifest_path<'a>(path: &'a str, manifest: &str) -> Result<&'a str, PluginError> {
    path.strip_prefix("./")
        .filter(|path| path.split('/').all(is_plain_file_name))
        .ok_or_else(|| unknown_form(manifest, "names a file outside the plugin"))
}
