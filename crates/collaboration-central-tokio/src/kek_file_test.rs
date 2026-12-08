use super::{KekFileError, load_kek_document_from_file};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use std::fs::{self, Permissions};
use std::os::unix::fs::{PermissionsExt as _, symlink};
use tempfile::TempDir;

const KEK_ID_1: &str = "0195c1e0-0000-7000-8000-000000000001";

fn sample_doc() -> String {
    format!(
        r#"[{{"kek_id":"{KEK_ID_1}","generation":1,"key_b64url":"{}","role":"write"}}]"#,
        URL_SAFE_NO_PAD.encode([0x55u8; 32]),
    )
}

#[test]
fn loads_valid_0600_file_in_0700_directory() {
    let dir = TempDir::new().expect("tempdir");
    let secret_dir = dir.path().join("keks");
    fs::create_dir(&secret_dir).expect("mkdir");
    fs::set_permissions(&secret_dir, Permissions::from_mode(0o700)).expect("chmod dir");
    let file = secret_dir.join("keks.json");
    fs::write(&file, sample_doc()).expect("write");
    fs::set_permissions(&file, Permissions::from_mode(0o600)).expect("chmod file");

    let doc = load_kek_document_from_file(&file).expect("valid kek file loads");
    assert_eq!(doc.write_generation(), 1);
    assert_eq!(doc.write_kek().kek_id().as_str(), KEK_ID_1);
}

#[test]
fn refuses_world_readable_file_or_directory_and_symlinks() {
    let dir = TempDir::new().expect("tempdir");
    let secret_dir = dir.path().join("keks");
    fs::create_dir(&secret_dir).expect("mkdir");
    fs::set_permissions(&secret_dir, Permissions::from_mode(0o700)).expect("chmod dir");
    let file = secret_dir.join("keks.json");
    fs::write(&file, sample_doc()).expect("write");

    // 0644 file refused.
    fs::set_permissions(&file, Permissions::from_mode(0o644)).expect("chmod 0644");
    assert!(matches!(
        load_kek_document_from_file(&file),
        Err(KekFileError::UnsafeFile(_))
    ));

    // Symlink file refused.
    fs::set_permissions(&file, Permissions::from_mode(0o600)).expect("chmod 0600");
    let link = secret_dir.join("keks-link.json");
    symlink(&file, &link).expect("symlink file");
    assert!(matches!(
        load_kek_document_from_file(&link),
        Err(KekFileError::UnsafeFile(_))
    ));

    // 0755 parent directory refused.
    fs::set_permissions(&secret_dir, Permissions::from_mode(0o755)).expect("chmod 0755");
    assert!(matches!(
        load_kek_document_from_file(&file),
        Err(KekFileError::UnsafeDirectory(_))
    ));

    // Symlink parent directory refused.
    fs::set_permissions(&secret_dir, Permissions::from_mode(0o700)).expect("chmod 0700");
    let dir_link = dir.path().join("keks-dir-link");
    symlink(&secret_dir, &dir_link).expect("symlink dir");
    assert!(matches!(
        load_kek_document_from_file(&dir_link.join("keks.json")),
        Err(KekFileError::UnsafeDirectory(_))
    ));
}
