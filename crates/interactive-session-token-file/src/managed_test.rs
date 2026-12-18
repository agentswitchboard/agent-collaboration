use std::{
    ffi::OsStr,
    fs,
    os::unix::fs::{MetadataExt as _, PermissionsExt as _, symlink},
};

use super::{ManagedSessionTokenFiles, is_managed_temp_file_name, is_managed_token_file_name};
use crate::TokenFileError;

const FIRST_TOKEN: &str = "sb_mcp_00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";
const SECOND_TOKEN: &str =
    "sb_mcp_ffeeddccbbaa99887766554433221100ffeeddccbbaa99887766554433221100";

#[test]
fn managed_file_names_use_the_exact_session_id_and_a_separate_namespace() {
    let files = ManagedSessionTokenFiles::new("/service");
    let path = files.path_for("abc");
    assert_eq!(path.parent(), Some(files.directory().as_path()));
    assert_eq!(
        path.file_name().unwrap(),
        "managed-ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad.token"
    );
    assert_ne!(files.path_for("abc"), files.path_for("Abc"));
    assert!(is_managed_token_file_name(path.file_name().unwrap()));
    assert!(!is_managed_token_file_name(OsStr::new(
        &crate::token_file_name("abc")
    )));
    assert!(!is_managed_token_file_name(OsStr::new(&format!(
        "managed-{}.token",
        "A".repeat(64)
    ))));
    assert!(is_managed_temp_file_name(OsStr::new(
        ".managed-00112233445566778899aabbccddeeff.tmp"
    )));
    assert!(!is_managed_temp_file_name(OsStr::new(
        ".managed-00112233445566778899aabbccddeeFF.tmp"
    )));
}

#[test]
fn rotation_publishes_a_fresh_inode_and_leaves_an_open_reader_on_its_original_token() {
    use std::io::Read as _;

    let service = tempfile::tempdir().unwrap();
    fs::set_permissions(service.path(), fs::Permissions::from_mode(0o755)).unwrap();
    let files = ManagedSessionTokenFiles::new(service.path());
    assert!(files.read("chat").unwrap().is_none());
    let path = files.write_atomic_replace("chat", FIRST_TOKEN).unwrap();
    let mut old_reader = fs::File::open(&path).unwrap();

    assert_eq!(
        files.write_atomic_replace("chat", SECOND_TOKEN).unwrap(),
        path
    );

    let new_metadata = fs::metadata(&path).unwrap();
    assert_ne!(old_reader.metadata().unwrap().ino(), new_metadata.ino());
    assert_eq!(new_metadata.mode() & 0o777, 0o600);
    assert_eq!(
        fs::metadata(files.directory()).unwrap().mode() & 0o777,
        0o700
    );
    assert_eq!(fs::metadata(service.path()).unwrap().mode() & 0o777, 0o755);
    let mut original = String::new();
    old_reader.read_to_string(&mut original).unwrap();
    assert_eq!(original, FIRST_TOKEN);
    assert_eq!(files.read("chat").unwrap().unwrap().as_str(), SECOND_TOKEN);
    assert_eq!(fs::read_dir(files.directory()).unwrap().count(), 1);
}

#[test]
fn a_symlinked_managed_token_file_is_refused_without_reading_its_target() {
    let service = tempfile::tempdir().unwrap();
    let files = ManagedSessionTokenFiles::new(service.path());
    let target = files.write_atomic_replace("target", FIRST_TOKEN).unwrap();
    symlink(target, files.path_for("chat")).unwrap();

    let refused = files.read("chat").unwrap_err();

    assert!(matches!(refused, TokenFileError::UnsafeFile(path) if path == files.path_for("chat")));
}

#[test]
fn unsafe_directory_descriptors_refuse_reads_and_writes() {
    let service = tempfile::tempdir().unwrap();
    let files = ManagedSessionTokenFiles::new(service.path());
    files.write_atomic_replace("chat", FIRST_TOKEN).unwrap();
    fs::set_permissions(files.directory(), fs::Permissions::from_mode(0o755)).unwrap();

    assert!(matches!(
        files.read("chat"),
        Err(TokenFileError::UnsafeDirectory(_))
    ));
    assert!(matches!(
        files.write_atomic_replace("chat", SECOND_TOKEN),
        Err(TokenFileError::UnsafeDirectory(_))
    ));
    assert_eq!(
        fs::metadata(files.directory()).unwrap().mode() & 0o777,
        0o755
    );

    let links = tempfile::tempdir().unwrap();
    let service_link = links.path().join("service-link");
    symlink(service.path(), &service_link).unwrap();
    let linked_service = ManagedSessionTokenFiles::new(service_link.join("."));
    assert!(matches!(
        linked_service.read("chat"),
        Err(TokenFileError::UnsafeServiceDirectory(_))
    ));
    assert!(matches!(
        linked_service.write_atomic_replace("chat", SECOND_TOKEN),
        Err(TokenFileError::UnsafeServiceDirectory(_))
    ));

    let linked_tokens = ManagedSessionTokenFiles::new(links.path());
    symlink(files.directory(), linked_tokens.directory()).unwrap();
    assert!(matches!(
        linked_tokens.read("chat"),
        Err(TokenFileError::UnsafeDirectory(_))
    ));
    assert!(matches!(
        linked_tokens.write_atomic_replace("chat", SECOND_TOKEN),
        Err(TokenFileError::UnsafeDirectory(_))
    ));
    assert_eq!(
        fs::read_to_string(files.path_for("chat")).unwrap(),
        FIRST_TOKEN
    );
}

#[test]
fn invalid_or_shared_managed_tokens_fail_closed() {
    let service = tempfile::tempdir().unwrap();
    let files = ManagedSessionTokenFiles::new(service.path());
    let path = files.write_atomic_replace("chat", FIRST_TOKEN).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(matches!(
        files.read("chat"),
        Err(TokenFileError::UnsafeFile(_))
    ));

    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(matches!(
        files.write_atomic_replace("chat", "sb_mcp_invalid"),
        Err(TokenFileError::InvalidToken(_))
    ));
    assert_eq!(files.read("chat").unwrap().unwrap().as_str(), FIRST_TOKEN);

    fs::write(&path, format!("{FIRST_TOKEN}{}", "0".repeat(256))).unwrap();
    assert!(matches!(
        files.read("chat"),
        Err(TokenFileError::InvalidToken(_))
    ));
}

#[test]
fn a_failed_rename_cleans_its_temporary_file() {
    let service = tempfile::tempdir().unwrap();
    let files = ManagedSessionTokenFiles::new(service.path());
    let path = files.path_for("chat");
    fs::create_dir(files.directory()).unwrap();
    fs::set_permissions(files.directory(), fs::Permissions::from_mode(0o700)).unwrap();
    fs::create_dir(&path).unwrap();

    assert!(files.write_atomic_replace("chat", FIRST_TOKEN).is_err());
    assert_eq!(fs::read_dir(files.directory()).unwrap().count(), 1);
    assert!(path.is_dir());
}
