use super::*;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::{error::Error, fs};
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn Error>>;

fn private_root() -> io::Result<TempDir> {
    let root = tempfile::tempdir()?;
    fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700))?;
    Ok(root)
}

fn write_item(root: &Path, bytes: &[u8]) -> io::Result<PathBuf> {
    let path = root.join("debug-fleet-credential.json");
    fs::write(&path, bytes)?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
    Ok(path)
}

fn ready_store(root: &Path) -> io::Result<DebugFileFleetCredentialStore> {
    match DebugFileFleetCredentialStore::try_for_isolated_root(root) {
        DebugCredentialLookup::Ready(store) => Ok(store),
        DebugCredentialLookup::Absent | DebugCredentialLookup::Rejected => Err(io::Error::other(
            "private fixture credential was not selected",
        )),
    }
}

fn assert_rejected(root: &Path) {
    assert!(matches!(
        DebugFileFleetCredentialStore::try_for_isolated_root(root),
        DebugCredentialLookup::Rejected
    ));
}

#[test]
fn absent_only_for_missing_file_or_directory_under_permitted_paths() -> TestResult {
    let root = private_root()?;
    for path in [root.path().to_owned(), root.path().join("missing")] {
        if !matches!(
            DebugFileFleetCredentialStore::try_for_isolated_root(&path),
            DebugCredentialLookup::Absent
        ) {
            return Err("missing file or directory was not classified as absent".into());
        }
    }
    assert_rejected(Path::new("relative"));
    assert_rejected(&root.path().join("missing/.CODEX-ROUTER/child"));
    assert_rejected(&root.path().join("missing/../child"));
    Ok(())
}

#[test]
fn forbidden_components_and_symlinked_ancestors_never_select_a_store() -> TestResult {
    let root = private_root()?;
    for forbidden in [".codex-router", ".CODEX-ROUTER"] {
        let nested = tempfile::tempdir_in(root.path())?;
        let child = nested.path().join(forbidden).join("child");
        fs::create_dir_all(&child)?;
        fs::set_permissions(&child, fs::Permissions::from_mode(0o700))?;
        write_item(&child, b"first")?;
        assert_rejected(&child);
    }
    let link = root.path().join("alias");
    symlink(root.path(), &link)?;
    let child = tempfile::tempdir_in(root.path())?;
    fs::set_permissions(child.path(), fs::Permissions::from_mode(0o700))?;
    write_item(child.path(), b"first")?;
    assert_rejected(&link.join(child.path().strip_prefix(root.path())?));
    Ok(())
}

#[test]
fn compare_and_save_replaces_only_the_expected_item_or_absence() -> TestResult {
    let root = private_root()?;
    let path = write_item(root.path(), b"first")?;
    let store = ready_store(root.path())?;
    if store.refresh_lock_path() != root.path().canonicalize()?.join("debug-central-login.lock") {
        return Err("refresh lock outside the normalized root".into());
    }
    let old = fs::File::open(&path)?;
    if store.load()?.as_ref().map(|v| v.as_slice()) != Some(b"first".as_slice()) {
        return Err("load did not return the original bytes".into());
    }
    store.compare_and_save(Some(b"first"), b"second")?;
    let saved = fs::metadata(&path)?;
    if old.metadata()?.ino() == saved.ino() || saved.mode() & 0o777 != 0o600 {
        return Err("save did not install a new private file".into());
    }
    for stale in [Some(b"first".as_slice()), None] {
        if store.compare_and_save(stale, b"stale") != Err(FleetCredentialError::Changed)
            || fs::read(&path)? != b"second"
        {
            return Err("stale save failed to preserve the successor".into());
        }
    }
    fs::remove_file(&path)?;
    if store.load()?.is_some()
        || store.compare_and_save(Some(b"second"), b"stale") != Err(FleetCredentialError::Changed)
        || path.try_exists()?
    {
        return Err("stale save did not respect deletion".into());
    }
    store.compare_and_save(None, b"third")?;
    if fs::read(path)? != b"third" || fs::read_dir(root.path())?.count() != 1 {
        return Err("creation did not leave just the expected credential".into());
    }
    Ok(())
}

#[test]
fn file_size_boundary_applies_at_lookup_load_and_save() -> TestResult {
    let root = private_root()?;
    let largest = vec![7; 65_536];
    let oversized = vec![8; 65_537];
    let path = write_item(root.path(), &largest)?;
    let store = ready_store(root.path())?;
    if store.load()?.as_deref() != Some(&largest) {
        return Err("credential at the limit did not load".into());
    }
    if store.compare_and_save(Some(&largest), &oversized) != Err(FleetCredentialError::Save)
        || fs::read(&path)? != largest
    {
        return Err("oversized save did not preserve the original".into());
    }
    store.compare_and_save(Some(&largest), &largest)?;
    fs::write(&path, oversized)?;
    assert_rejected(root.path());
    if !matches!(store.load(), Err(FleetCredentialError::Read)) {
        return Err("oversized credential was not rejected on reload".into());
    }
    Ok(())
}

#[test]
fn permissions_and_file_type_are_rechecked_after_selection() -> TestResult {
    let root = private_root()?;
    let path = write_item(root.path(), b"first")?;
    let store = ready_store(root.path())?;
    fs::set_permissions(root.path(), fs::Permissions::from_mode(0o755))?;
    assert_inaccessible(root.path(), &store);
    fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700))?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644))?;
    assert_inaccessible(root.path(), &store);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
    let original = root.path().join("original");
    fs::rename(&path, &original)?;
    symlink(&original, &path)?;
    assert_inaccessible(root.path(), &store);
    if fs::read(&original)? != b"first" {
        return Err("symlink target changed".into());
    }
    fs::remove_file(&path)?;
    fs::create_dir(&path)?;
    assert_inaccessible(root.path(), &store);
    Ok(())
}

#[test]
fn fifo_at_credential_path_is_rejected_without_blocking() -> TestResult {
    let root = private_root()?;
    let path = write_item(root.path(), b"first")?;
    let store = ready_store(root.path())?;
    fs::remove_file(&path)?;
    let made = std::process::Command::new("/usr/bin/mkfifo")
        .args(["-m", "600"])
        .arg(&path)
        .status()?;
    if !made.success() || fs::symlink_metadata(&path)?.mode() & 0o777 != 0o600 {
        return Err("owner-only FIFO fixture was not created".into());
    }
    assert_rejected(root.path());
    // A blocking open of a FIFO with no writer never returns; run the load on
    // its own thread so a regression fails here instead of hanging the suite.
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || sender.send(store.load()));
    match receiver.recv_timeout(std::time::Duration::from_secs(5)) {
        Ok(Err(FleetCredentialError::Read)) => Ok(()),
        Ok(other) => Err(format!("FIFO load was not refused: {other:?}").into()),
        Err(_) => Err("loading a FIFO credential blocked".into()),
    }
}

fn assert_inaccessible(root: &Path, store: &DebugFileFleetCredentialStore) {
    assert_rejected(root);
    assert!(matches!(store.load(), Err(FleetCredentialError::Read)));
    assert_eq!(
        store.compare_and_save(Some(b"first"), b"next"),
        Err(FleetCredentialError::Save)
    );
}

#[test]
fn competing_stores_cannot_both_replace_one_predecessor() -> TestResult {
    let root = private_root()?;
    let path = write_item(root.path(), b"first")?;
    let left = ready_store(root.path())?;
    let right = ready_store(root.path())?;
    let start = std::sync::Barrier::new(2);
    let (a, b) = std::thread::scope(|scope| {
        let worker = scope.spawn(|| {
            start.wait();
            left.compare_and_save(Some(b"first"), b"left")
        });
        start.wait();
        let result = right.compare_and_save(Some(b"first"), b"right");
        (worker.join(), result)
    });
    let winner: &[u8] = match (a.map_err(|_| "writer thread failed")?, b) {
        (Ok(()), Err(FleetCredentialError::Changed)) => b"left",
        (Err(FleetCredentialError::Changed), Ok(())) => b"right",
        _ => return Err("expected one winner and one stale writer".into()),
    };
    if fs::read(path)? != winner {
        return Err("saved bytes did not match the winning writer".into());
    }
    Ok(())
}

#[test]
fn failed_rename_removes_the_temporary_file() -> TestResult {
    let root = private_root()?;
    let destination = root.path().join("debug-fleet-credential.json");
    fs::create_dir(&destination)?;
    let dir = open_private_root(&normalize_router_root(root.path()))?;
    if replace_item(&dir, b"replacement").is_ok()
        || !destination.is_dir()
        || fs::read_dir(root.path())?.count() != 1
    {
        return Err("failed replacement changed the directory or left a temporary file".into());
    }
    Ok(())
}

#[cfg(target_vendor = "apple")]
#[test]
fn macos_expands_only_the_two_system_directory_aliases() {
    for (path, expected) in [
        ("/tmp/router", "/private/tmp/router"),
        ("/var/router", "/private/var/router"),
        ("/tmp-other/router", "/tmp-other/router"),
        ("/variable/router", "/variable/router"),
    ] {
        assert_eq!(normalize_router_root(Path::new(path)), Path::new(expected));
    }
}
