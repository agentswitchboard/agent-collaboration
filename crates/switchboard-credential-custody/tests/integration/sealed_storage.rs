use aws_lc_rs::digest::{SHA512, digest};
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::Path,
    sync::{Arc, Barrier},
    thread,
};
use switchboard_credential_custody::{
    CustodyAccountKey, CustodyDurability, CustodyError, CustodyStoreId,
    SealedFileCustodyBackend as Backend, SealedStoreRootKey, SecretCustodyBackend, WriteOutcome,
};
use zeroize::Zeroizing;

fn filename(key: &CustodyAccountKey) -> String {
    let prefix = digest(&SHA512, key.as_str().as_bytes()).as_ref()[..24]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    format!("{prefix}.sealed.v1")
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o7777
}

#[test]
fn records_reopen_only_with_the_original_store_account_and_wrap_key() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("private");
    let store = Backend::open(&root, 123).unwrap();
    let id = store.store_id();
    let account = CustodyAccountKey::core_data_key(id);
    let other = CustodyAccountKey::machine_handoff_sign_key(id);
    let path = root.join(filename(&account));
    let secret = b"confidential test material";
    assert_eq!(store.durability(), CustodyDurability::SealedLinuxDataVolume);
    assert_eq!(
        store.write_secret_if_absent(&account, secret).unwrap(),
        WriteOutcome::Created
    );
    assert_eq!(
        store.write_secret_if_absent(&account, b"wrong").unwrap(),
        WriteOutcome::AlreadyPresent
    );
    assert_eq!(mode(&root), 0o700);
    for file in [
        &root.join(".custody.lock"),
        &path,
        &root.join("wrap-key.bin"),
        &root.join("store-id"),
    ] {
        assert_eq!(mode(file), 0o600);
    }
    assert_eq!(
        fs::read_to_string(root.join("store-id")).unwrap(),
        id.to_string()
    );
    assert_eq!(fs::read(root.join("wrap-key.bin")).unwrap().len(), 32);
    let bytes = fs::read(&path).unwrap();
    assert_eq!(bytes[0], 1);
    assert_eq!(bytes.len(), secret.len() + 29);
    assert!(!bytes.windows(secret.len()).any(|w| w == secret));
    assert_eq!(fs::read_dir(&root).unwrap().count(), 4);
    drop(store);
    let store = Backend::open(&root, 123).unwrap();
    assert_eq!(store.store_id(), id);
    assert_eq!(&**store.read_secret(&account).unwrap().unwrap(), secret);
    store.put_secret(&account, secret).unwrap();
    assert_ne!(fs::read(&path).unwrap()[1..13], bytes[1..13]);
    fs::copy(&path, root.join(filename(&other))).unwrap();
    assert!(matches!(
        store.read_secret(&other),
        Err(CustodyError::InvalidEnvelope)
    ));
    for index in [0, 1, 13, bytes.len() - 1] {
        let mut changed = bytes.clone();
        changed[index] ^= 1;
        fs::write(&path, changed).unwrap();
        assert!(matches!(
            store.read_secret(&account),
            Err(CustodyError::InvalidEnvelope)
        ));
    }
    store.put_secret(&account, b"rotated").unwrap();
    assert_eq!(&**store.read_secret(&account).unwrap().unwrap(), b"rotated");
    assert!(store.delete_secret(&account).unwrap());
    assert!(!store.delete_secret(&account).unwrap());
    assert!(store.read_secret(&account).unwrap().is_none());
}

#[test]
fn injected_key_stays_off_disk_and_store_id_is_authenticated() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("volume");
    let open = |byte| {
        Backend::open_with_root_key(
            &root,
            SealedStoreRootKey::new(Zeroizing::new([byte; 32])),
            123,
        )
        .unwrap()
    };
    let store = open(1);
    let account = CustodyAccountKey::core_data_key(store.store_id());
    store.put_secret(&account, b"sample").unwrap();
    assert!(!root.join("wrap-key.bin").exists());
    assert_eq!(
        &**open(1).read_secret(&account).unwrap().unwrap(),
        b"sample"
    );
    assert!(open(2).read_secret(&account).is_err());
    assert!(matches!(
        Backend::open(&root, 123),
        Err(CustodyError::KeyMissing)
    ));
    fs::write(
        root.join("store-id"),
        CustodyStoreId::generate(123).unwrap().to_string(),
    )
    .unwrap();
    assert!(open(1).read_secret(&account).is_err());
}

#[test]
fn refuses_unsafe_root_and_each_kind_of_child_on_every_operation() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("private");
    let store = Backend::open(&root, 123).unwrap();
    let alias = dir.path().join("alias");
    symlink(&root, &alias).unwrap();
    assert!(Backend::open(&alias, 123).is_err());
    fs::set_permissions(&root, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(Backend::open(&root, 123).is_err());
    let account = CustodyAccountKey::core_data_key(store.store_id());
    assert!(store.put_secret(&account, b"sample").is_err());
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
    let record = filename(&account);
    for name in [".custody.lock", &record, "wrap-key.bin", "store-id"] {
        for kind in ["symlink", "hardlink", "mode", "directory"] {
            let child = root.join(name);
            let source = dir.path().join(format!("saved-{name}-{kind}"));
            if name == record {
                store.put_secret(&account, b"secret").unwrap();
            }
            fs::rename(&child, &source).unwrap();
            match kind {
                "symlink" => symlink(&source, &child).unwrap(),
                "hardlink" => fs::hard_link(&source, &child).unwrap(),
                "mode" => {
                    fs::copy(&source, &child).unwrap();
                    fs::set_permissions(&child, fs::Permissions::from_mode(0o640)).unwrap();
                }
                _ => fs::create_dir(&child).unwrap(),
            }
            if name == record {
                assert!(store.read_secret(&account).is_err());
                assert!(store.write_secret_if_absent(&account, b"x").is_err());
                assert!(store.put_secret(&account, b"x").is_err());
                assert!(store.delete_secret(&account).is_err());
            } else {
                assert!(Backend::open(&root, 123).is_err());
            }
            if kind == "directory" {
                fs::remove_dir(&child).unwrap();
            } else {
                fs::remove_file(&child).unwrap();
            }
            fs::rename(source, child).unwrap();
        }
    }
}

#[test]
fn concurrent_initializers_publish_one_complete_key_and_record() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("volume");
    let ready = Arc::new(Barrier::new(6));
    // Spawn all six before joining, otherwise the first barrier never releases.
    let writers = [0, 1, 2, 3, 4, 5].map(|index| {
        let root = root.clone();
        let ready = Arc::clone(&ready);
        thread::spawn(move || {
            ready.wait();
            let store = Backend::open(&root, 123).unwrap();
            let id = store.store_id();
            let key = CustodyAccountKey::core_data_key(id);
            let outcome = store.write_secret_if_absent(&key, &[index; 32]).unwrap();
            (
                id,
                outcome,
                index,
                store.read_secret(&key).unwrap().unwrap(),
            )
        })
    });
    let results = writers
        .into_iter()
        .map(|t| t.join().unwrap())
        .collect::<Vec<_>>();
    let winners = results
        .iter()
        .filter(|r| r.1 == WriteOutcome::Created)
        .collect::<Vec<_>>();
    assert_eq!(winners.len(), 1);
    for (id, _, _, bytes) in &results {
        assert_eq!(*id, winners[0].0);
        assert_eq!(bytes.as_slice(), [winners[0].2; 32]);
    }
    assert_eq!(fs::read_dir(root).unwrap().count(), 4);
}

#[test]
fn must_exist_and_damaged_metadata_never_reprovision() {
    use switchboard_credential_custody::DataKeyCreation;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("private");
    let existing = || Backend::open_with_creation(&root, 123, DataKeyCreation::MustExist);
    assert!(matches!(existing(), Err(CustodyError::KeyMissing)));
    assert!(!root.exists());
    let backend = Backend::open(&root, 123).unwrap();
    let account = CustodyAccountKey::core_data_key(backend.store_id());
    backend.put_secret(&account, b"secret").unwrap();
    fs::write(root.join(".orphan.tmp"), b"partial").unwrap();
    assert_eq!(
        &**existing().unwrap().read_secret(&account).unwrap().unwrap(),
        b"secret"
    );
    for name in ["store-id", "wrap-key.bin"] {
        let child = root.join(name);
        let saved = dir.path().join(name);
        fs::rename(&child, &saved).unwrap();
        assert!(matches!(existing(), Err(CustodyError::KeyMissing)));
        assert!(matches!(
            Backend::open(&root, 123),
            Err(CustodyError::KeyMissing)
        ));
        assert!(!child.exists());
        fs::rename(&saved, &child).unwrap();
    }
    fs::write(root.join(filename(&account)), [1; 8]).unwrap();
    assert!(backend.read_secret(&account).is_err());
    fs::write(root.join("wrap-key.bin"), [1; 31]).unwrap();
    assert!(matches!(existing(), Err(CustodyError::InvalidKey)));
}

#[test]
fn injected_key_record_uses_raw_uuid_salt_and_textual_store_aad() {
    use aws_lc_rs::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("volume");
    let provision = |root: &Path| {
        Backend::open_with_root_key(root, SealedStoreRootKey::new(Zeroizing::new([5; 32])), 1)
            .unwrap()
    };
    drop(provision(&root));
    fs::write(root.join("store-id"), super::ID).unwrap();
    let store = provision(&root);
    let account = CustodyAccountKey::core_data_key(store.store_id());
    store.put_secret(&account, b"fixture").unwrap();
    let path = root.join(filename(&account));
    let other = dir.path().join("other");
    let second = provision(&other);
    fs::copy(&path, other.join(filename(&account))).unwrap();
    assert!(matches!(
        second.read_secret(&account),
        Err(CustodyError::InvalidEnvelope)
    ));
    let mut record = fs::read(path).unwrap();
    let key = STANDARD
        .decode("D8nzhxidOOMGJGOxe8pgCC97qRc/BiHIWYlOoUbje4U=")
        .unwrap();
    let aad=STANDARD.decode("c3dpdGNoYm9hcmQuc2VhbGVkLWZpbGUtY3VzdG9keS5yZWNvcmQudjEAAQAAACQwMThmMDAxMS0yMjMzLTc0NDQtODU1NS02Njc3ODg5OWFhYmIAAAAyY29yZS1kYXRhLWtleTowMThmMDAxMS0yMjMzLTc0NDQtODU1NS02Njc3ODg5OWFhYmI=").unwrap();
    let nonce = Nonce::assume_unique_for_key(record[1..13].try_into().unwrap());
    let cipher = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, &key).unwrap());
    assert_eq!(
        cipher
            .open_in_place(nonce, Aad::from(aad.as_slice()), &mut record[13..])
            .unwrap(),
        b"fixture"
    );
}
