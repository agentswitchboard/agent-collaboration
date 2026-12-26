//! Looks files up through the disk itself, as the programs do. On a Mac `Hooks/Hooks.json`
//! is also `hooks/hooks.json`.
use super::unknown_form;
use crate::{PluginError, plugin_reference::is_plain_file_name};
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

    pub(super) fn read(&self, path: &str) -> Result<Value, PluginError> {
        let full = self.at(path);
        if !self.exists(path)? {
            return Err(unknown_form(path, "is named by the manifest but missing"));
        }
        let metadata = fs::symlink_metadata(&full)?;
        if !metadata.is_file() || metadata.len() > MAX_DECLARATION_BYTES {
            return Err(unknown_form(path, "is not a readable file"));
        }
        serde_json::from_slice(&fs::read(full)?)
            .map_err(|_| unknown_form(path, "is not readable JSON"))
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
