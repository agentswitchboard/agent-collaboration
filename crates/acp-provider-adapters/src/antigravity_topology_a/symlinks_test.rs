use super::*;
#[test]
fn profile_inventory_is_read_only_and_distinguishes_unsafe_links() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let shared = root.join("shared");
    let fresh = root.join("fresh");
    let home = root.join("used");
    let data = home.join(".gemini/antigravity-cli");
    let check = |path: &Path| any_profile_has_unmigrated_data([path], &shared);
    assert!(!check(&fresh));
    verify_profile_topology_a_safety(&fresh, &shared).unwrap();
    assert!(!fresh.exists() && !shared.exists());
    create_tree(&data).unwrap();
    fs::write(data.join(HISTORY), "keep").unwrap();
    assert!(any_profile_has_unmigrated_data(
        [fresh.as_path(), home.as_path()],
        &shared
    ));
    verify_profile_topology_a_safety(&home, &shared).unwrap();
    assert_eq!(fs::read(data.join(HISTORY)).unwrap(), b"keep");
    assert_eq!(fs::read_dir(&data).unwrap().count(), 1);
    assert!(!shared.exists());
    fs::remove_file(data.join(HISTORY)).unwrap();
    for name in ["skills", "plugin_data"] {
        let link = data.join(name);
        symlink(&root, &link).unwrap();
        assert!(!check(&home));
        assert!(matches!(
            verify_profile_topology_a_safety(&home, &shared),
            Err(Error::ConflictingSymlink { .. })
        ));
        fs::remove_file(link).unwrap();
    }
    let config = root.join("config/skills");
    create_tree(&config).unwrap();
    create_tree(&shared.join("skills")).unwrap();
    fs::write(shared.join("skills/item"), "older").unwrap();
    symlink(&config, data.join("skills")).unwrap();
    assert!(check(&home));
    verify_profile_topology_a_safety(&home, &shared).unwrap();
    assert_eq!(fs::read_link(data.join("skills")).unwrap(), config);
    assert_eq!(fs::read_dir(&data).unwrap().count(), 1);
    assert_eq!(fs::read(shared.join("skills/item")).unwrap(), b"older");
    ensure_profile_topology_a_symlinks(&fresh, &shared).unwrap();
    assert!(!check(&fresh));
    assert!(!any_profile_has_unmigrated_data([home.as_path()], &data));
    verify_profile_topology_a_safety(&home, &data).unwrap();
}
#[test]
fn agy_skills_links_preserve_legacy_and_reject_foreign_targets() {
    use crate::antigravity_profile_adapter::prepare_profile_for_launch;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let home = root.join("home");
    let data = home.join(".gemini/antigravity-cli");
    let shared = root.join("shared");
    let config = root.join("config/skills");
    create_tree(&config).unwrap();
    create_tree(&data.join("conversations")).unwrap();
    fs::write(data.join("conversations/chat"), "keep").unwrap();
    symlink(&config, data.join("skills")).unwrap();
    let launch = || prepare_profile_for_launch(&root, &home, Some(&shared), true);
    assert!(matches!(
        ensure_profile_topology_a_symlinks(&home, &shared),
        Err(Error::UnmigratedExistingData { .. })
    ));
    launch().unwrap();
    assert!(!shared.exists());
    create_tree(&shared.join("skills")).unwrap();
    fs::write(shared.join("skills/existing"), "different").unwrap();
    fs::write(config.join("native"), "keep").unwrap();
    assert!(matches!(
        ensure_profile_topology_a_symlinks(&home, &shared),
        Err(Error::UnmigratedExistingData { entries }) if entries.contains(&data.join("skills")) && entries.contains(&data.join("conversations"))
    ));
    launch().unwrap();
    assert_eq!(fs::read_link(data.join("skills")).unwrap(), config);
    assert_eq!(
        fs::read(shared.join("skills/existing")).unwrap(),
        b"different"
    );
    assert_eq!(fs::read(config.join("native")).unwrap(), b"keep");
    assert!(!data.join("brain").exists());
    let conversations = data.join("conversations");
    fs::rename(&conversations, data.join("original")).unwrap();
    symlink(&root, &conversations).unwrap();
    assert!(
        matches!(ensure_profile_topology_a_symlinks(&home,&shared),Err(Error::ConflictingSymlink{path}) if path==conversations)
    );
    assert!(launch().is_err());
    fs::remove_file(&conversations).unwrap();
    fs::rename(data.join("original"), &conversations).unwrap();
    // A conflict after skills in the shared list must also win.
    symlink(&root, data.join("plugin_data")).unwrap();
    assert!(launch().is_err());
    fs::remove_file(data.join("plugin_data")).unwrap();
    fs::remove_file(shared.join("skills/existing")).unwrap();
    launch().unwrap();
    fs::remove_dir(shared.join("skills")).unwrap();
    symlink(&config, shared.join("skills")).unwrap();
    let fresh = root.join("fresh");
    prepare_profile_for_launch(&root, &fresh, Some(&shared), true).unwrap();
    assert_eq!(
        fresh
            .join(".gemini/antigravity-cli/skills")
            .canonicalize()
            .unwrap(),
        config
    );
    fs::remove_file(shared.join("skills")).unwrap();
    symlink(&root, shared.join("skills")).unwrap();
    assert!(prepare_profile_for_launch(&root, &fresh, Some(&shared), true).is_err());
    fs::remove_file(shared.join("skills")).unwrap();
    fs::remove_file(data.join("skills")).unwrap();
    symlink(&root, data.join("skills")).unwrap();
    assert!(launch().is_err());
    fs::remove_file(data.join("skills")).unwrap();
    fs::rename(data.join("conversations"), data.join("saved")).unwrap();
    symlink(&root, data.join("conversations")).unwrap();
    assert!(launch().is_err());
}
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
