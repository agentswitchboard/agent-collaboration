use super::*;
#[test]
fn provision_only_after_full_inspection() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let data = home.join(".gemini/antigravity-cli");
    let shared = tmp.path().join("shared");
    let run = || ensure_profile_topology_a_symlinks(&home, &shared);
    create_tree(&data.join("brain")).unwrap();
    fs::write(data.join("settings.json"), "private").unwrap();
    fs::write(data.join(HISTORY), "keep").unwrap();
    assert!(matches!(run(), Err(Error::UnmigratedExistingData { .. })));
    assert!(!shared.exists());
    fs::write(data.join(HISTORY), "").unwrap();
    fs::write(data.join("brain/plan"), "keep").unwrap();
    assert!(matches!(run(), Err(Error::UnmigratedExistingData { .. })));
    fs::remove_file(data.join("brain/plan")).unwrap();
    symlink(&home, data.join("skills")).unwrap();
    assert!(matches!(run(), Err(Error::ConflictingSymlink { .. })));
    assert!(!shared.exists());
    fs::remove_file(data.join("skills")).unwrap();
    assert_eq!(run().unwrap().replaced_empty, 2);
    assert_eq!(run().unwrap().already_linked, 10);
    assert_eq!(fs::read(data.join("settings.json")).unwrap(), b"private");
    assert!(matches!(
        ensure_profile_topology_a_symlinks(&home, &data),
        Err(Error::SameAsSharedTarget)
    ));
    assert_eq!(
        ensure_profile_topology_a_symlinks(&tmp.path().join("fresh"), &shared)
            .unwrap()
            .created,
        10
    );
    for sub in ["", ".gemini", ".gemini/antigravity-cli"] {
        let other = tempfile::tempdir().unwrap();
        let profile = other.path().join("profile");
        let path = profile.join(sub);
        let path: PathBuf = path.components().collect();
        create_tree(path.parent().unwrap()).unwrap();
        symlink(&home, path).unwrap();
        assert!(ensure_profile_topology_a_symlinks(&profile, &shared).is_err());
    }
}
