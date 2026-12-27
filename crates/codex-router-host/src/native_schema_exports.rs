//! Codex's message schemas, exported by the program itself into a private folder.
use codex_native_integration::ExecutableIdentity;
use std::path::Path;

/// Ask this executable for its schemas. `directory` is private to the exports of one caller,
/// who makes one at a time.
pub(crate) async fn export_native_schema(
    executable: &ExecutableIdentity,
    directory: &Path,
) -> std::io::Result<codex_native_integration::NativeSchemaExport> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    match std::fs::DirBuilder::new().mode(0o700).create(directory) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    let metadata = std::fs::symlink_metadata(directory)?;
    if !directory.is_absolute() || !metadata.is_dir() || metadata.permissions().mode() & 0o077 != 0
    {
        return Err(std::io::Error::other(
            "schema export directory must be private and absolute",
        ));
    }
    remove_abandoned_schema_exports(directory);
    let suffix = String::from(collaboration_runtime::new_service_uuid()?);
    let output = directory.join(format!("{SCHEMA_EXPORT_PREFIX}{suffix}"));
    let export = codex_native_integration::NativeSchemaExport::generate(executable, &output)
        .await
        .map_err(std::io::Error::other);
    // The export holds the bundle in memory; the folder is not read again.
    remove_schema_export_folder(&output);
    export
}

/// Each schema export is written to a fresh `native-schema-export-<UUIDv7>` folder.
const SCHEMA_EXPORT_PREFIX: &str = "native-schema-export-";

/// Removes export folders a crashed or interrupted start left behind. Only this
/// Host prepares exports in its directory, so none of them is in use now.
fn remove_abandoned_schema_exports(directory: &Path) {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    for entry in entries.filter_map(Result::ok) {
        let is_export = entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with(SCHEMA_EXPORT_PREFIX));
        if is_export {
            remove_schema_export_folder(&entry.path());
        }
    }
}

fn remove_schema_export_folder(folder: &Path) {
    match std::fs::remove_dir_all(folder) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => tracing::warn!(
            folder = %folder.display(),
            %error,
            "schema export folder could not be removed; the next start retries"
        ),
    }
}
