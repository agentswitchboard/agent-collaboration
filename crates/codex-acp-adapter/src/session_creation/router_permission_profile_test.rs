use super::*;
use std::os::unix::fs::{PermissionsExt, symlink};

async fn resolved_profile(root: &Path, access: RouterAccess) -> RouterSessionProfile {
    let host = HostLocations::resolve_for_paths(
        access,
        root.join("home"),
        &root.join("active"),
        &root.join("system"),
        current_effective_uid(),
        &[root.join("explicit"), root.join("alias")],
    )
    .await
    .unwrap();
    RouterSessionProfile::with_host(access, &root.join("work"), &root.join("scratch/abc"), &host)
}

#[tokio::test]
async fn workspace_grants_only_verified_private_pnpm_directories() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().canonicalize().unwrap();
    let system = root.join("system");
    std::fs::create_dir(&system).unwrap();
    let uid = current_effective_uid();
    let locks = [
        "pnpm-store-operation-locks",
        "pnpm-dir-locks",
        "pnpm-verify-deps-install-locks",
        "pnpm-modules-swaps",
    ]
    .map(|prefix| system.join(format!("{prefix}-{uid}")));

    let workspace = resolved_profile(&root, RouterAccess::WorkspaceWrite).await;
    let grants = filesystem(&workspace.native_config(), workspace.name());
    assert!(!grants.contains_key(system.to_str().unwrap()));
    for lock in &locks {
        let metadata = lock.symlink_metadata().unwrap();
        assert!(metadata.is_dir());
        assert_eq!(metadata.permissions().mode() & 0o7777, 0o700);
        assert_eq!(grants[lock.to_str().unwrap()], "write");
    }

    let moved = root.join("moved");
    std::fs::rename(&locks[0], &moved).unwrap();
    symlink(&moved, &locks[0]).unwrap();
    let filtered = resolved_profile(&root, RouterAccess::WorkspaceWrite).await;
    let mut expected = workspace.writable_roots;
    assert!(expected.remove(locks[0].to_str().unwrap()));
    assert_eq!(filtered.writable_roots, expected);
}

#[tokio::test]
async fn restricted_tsx_cache_excludes_a_symlink_for_the_current_uid() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().canonicalize().unwrap();
    let cache = root.join(format!("home/.cache/tsx-{}", current_effective_uid()));
    std::fs::create_dir_all(&cache).unwrap();
    let restricted = resolved_profile(&root, RouterAccess::WriteRestricted).await;
    let mut expected = restricted.writable_roots;
    assert!(expected.remove(cache.to_str().unwrap()));

    let moved = root.join("moved");
    std::fs::rename(&cache, &moved).unwrap();
    symlink(&moved, &cache).unwrap();
    let filtered = resolved_profile(&root, RouterAccess::WriteRestricted).await;
    assert_eq!(filtered.writable_roots, expected);
}

#[tokio::test]
async fn both_profiles_include_only_real_default_and_explicit_skill_roots_as_reads() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().canonicalize().unwrap();
    for path in [
        "home/.agents/skills",
        "active/skills",
        "explicit",
        "system",
        "elsewhere",
    ] {
        std::fs::create_dir_all(root.join(path)).unwrap();
    }
    for alias in ["active/plugins", "alias"] {
        symlink(root.join("elsewhere"), root.join(alias)).unwrap();
    }
    for access in [RouterAccess::WorkspaceWrite, RouterAccess::WriteRestricted] {
        let profile = resolved_profile(&root, access).await;
        let grants = filesystem(&profile.native_config(), profile.name());
        for path in ["home/.agents/skills", "active/skills", "explicit"] {
            let skill = root.join(path);
            let key = skill.to_str().unwrap();
            assert_eq!(grants[key], "read");
            assert!(!profile.writable_roots.contains(key));
        }
        for path in ["active/plugins", "alias", "elsewhere"] {
            assert!(!grants.contains_key(root.join(path).to_str().unwrap()));
        }
    }
}

#[tokio::test]
async fn managed_resume_recreates_a_swept_workspace_scope_and_short_temp() {
    use codex_native_integration::{
        prepare_scratch_scope, remove_scope_pair, try_lock_scratch_scope_exclusively,
    };
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().canonicalize().unwrap();
    let scratch_root = root.join("scratch");
    let scratch = scratch_root.join("abc");
    let temp = root.join("t/ddaf35a19361");
    prepare_scratch_scope(&scratch).unwrap();
    let servers = crate::RouterThreadServers {
        grant: Some(crate::RouterThreadGrant {
            access: RouterAccess::WorkspaceWrite,
            working_directory: root.clone(),
            scratch_folder: scratch.clone(),
        }),
        servers: Vec::new(),
        settings: Map::new(),
    };
    let lock = try_lock_scratch_scope_exclusively(&scratch_root, "abc")
        .unwrap()
        .unwrap();
    remove_scope_pair(lock, &scratch, &scratch_root.join(".removing-abc"), |err| {
        panic!("unexpected temp removal error: {err}")
    })
    .unwrap();
    assert!(!scratch.try_exists().unwrap() && !temp.try_exists().unwrap());

    let mut catalog = crate::AcpSchemaCatalog::load().unwrap();
    let resume = servers
        .native_resume_config(&mut catalog, None)
        .await
        .unwrap();

    assert_eq!(
        resume.config["shell_environment_policy.set.TMPDIR"],
        json!(temp)
    );
    let grants = filesystem(&resume.config, "router-workspace-write");
    for path in [&scratch, &temp] {
        let meta = path.symlink_metadata().unwrap();
        assert!(meta.is_dir());
        assert_eq!(meta.permissions().mode() & 0o7777, 0o700);
        assert_eq!(grants[path.to_str().unwrap()], "write");
    }
    assert!(scratch.join(".last-used").is_file());
}

#[tokio::test]
async fn missing_scope_rejects_symlinked_scratch_parent_or_router_root_before_writes() {
    for alias in ["scratch", "router"] {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().canonicalize().unwrap();
        let router = root.join("router");
        let elsewhere = root.join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        if alias == "scratch" {
            std::fs::create_dir(&router).unwrap();
            symlink(&elsewhere, router.join("scratch")).unwrap();
        } else {
            symlink(&elsewhere, &router).unwrap();
        }

        let result = RouterSessionProfile::for_session_with_skill_roots(
            RouterAccess::WorkspaceWrite,
            &root,
            &router.join("scratch/abc"),
            &[],
        )
        .await;
        assert!(
            matches!(result, Err(SessionSetupError::HostLocationsUnavailable { location }) if location == "session temporary directory")
        );
        assert!(!router.join("t").try_exists().unwrap());
        assert_eq!(std::fs::read_dir(&elsewhere).unwrap().count(), 0);
    }
}

#[tokio::test]
async fn workspace_rejects_symlinked_scratch_before_creating_temp() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().canonicalize().unwrap();
    std::fs::create_dir(root.join("scratch")).unwrap();
    std::fs::create_dir(root.join("elsewhere")).unwrap();
    let scratch = root.join("scratch/abc");
    symlink(root.join("elsewhere"), &scratch).unwrap();
    let result = RouterSessionProfile::for_session_with_skill_roots(
        RouterAccess::WorkspaceWrite,
        &root,
        &scratch,
        &[],
    )
    .await;
    assert!(
        matches!(result, Err(SessionSetupError::HostLocationsUnavailable { location }) if location == "session temporary directory")
    );
    assert!(!root.join("t").try_exists().unwrap());
}

const HOME: &str = "/Users/owner";
const SCRATCH: &str = "/owner/scratch/abc";
const TEMP: &str = "/owner/t/ddaf35a19361";
const TEMPORARY_DIRECTORIES: [&str; 2] = ["/private/var/folders/xy/T", "/private/tmp"];

fn host(symlinked_locations: BTreeSet<&'static str>) -> HostLocations {
    HostLocations {
        extra_writes: Vec::new(),
        skill_roots: vec![PathBuf::from("/active/skills"), PathBuf::from(SCRATCH)],
        home: PathBuf::from(HOME),
        temporary_directories: TEMPORARY_DIRECTORIES.map(PathBuf::from).to_vec(),
        symlinked_locations,
    }
}

fn profile(access: RouterAccess) -> RouterSessionProfile {
    RouterSessionProfile::with_host(
        access,
        Path::new("/repo"),
        Path::new(SCRATCH),
        &host(BTreeSet::new()),
    )
}

fn under_home(locations: &[&str]) -> Vec<String> {
    locations
        .iter()
        .map(|location| format!("{HOME}/{location}"))
        .collect()
}

fn native_response(profile_id: &str, roots: &[String], network_access: bool) -> Value {
    json!({
        "activePermissionProfile":{"id":profile_id},
        "sandbox":{
            "type":"workspaceWrite",
            "writableRoots":roots,
            "networkAccess":network_access,
            "excludeTmpdirEnvVar":true,
            "excludeSlashTmp":true
        }
    })
}

fn filesystem(config: &Map<String, Value>, name: &str) -> Map<String, Value> {
    config[&format!("permissions.{name}.filesystem")]
        .as_object()
        .unwrap()
        .clone()
}

#[test]
fn each_mode_grants_scratch_and_its_own_tool_locations() {
    // Arrange
    let workspace = profile(RouterAccess::WorkspaceWrite).native_config();
    let restricted = profile(RouterAccess::WriteRestricted).native_config();

    // Act
    let workspace_filesystem = filesystem(&workspace, "router-workspace-write");
    let restricted_filesystem = filesystem(&restricted, "router-write-restricted");

    // Assert: workspace-write writes toolchain homes; write-restricted only caches and stores.
    for root in under_home(&WORKSPACE_TOOL_LOCATIONS) {
        assert_eq!(workspace_filesystem[&root], "write", "{root}");
    }
    for root in under_home(&RESTRICTED_TOOL_LOCATIONS) {
        assert_eq!(restricted_filesystem[&root], "write", "{root}");
    }
    for toolchain in under_home(&[".rustup", ".cargo", "Library/pnpm"]) {
        assert!(
            !restricted_filesystem.contains_key(&toolchain),
            "{toolchain}"
        );
    }
    for (config, name, parent) in [
        (&workspace, "router-workspace-write", ":workspace"),
        (&restricted, "router-write-restricted", ":read-only"),
    ] {
        assert_eq!(config["default_permissions"], name);
        assert_eq!(config[&format!("permissions.{name}.extends")], parent);
        assert_eq!(filesystem(config, name)[SCRATCH], "write");
        let roots = filesystem(config, name);
        assert_eq!(roots["/active/skills"], "read");
        for path in [
            "Library/Caches/mbx/shims",
            "Library/Caches/mbx/cargo-install",
            "Library/Caches/pnpm/dlx",
            "Library/Caches/ms-playwright",
            "Library/Caches/bazelisk",
            ".cache/uv/environments-v2",
            "Library/Caches/uv/environments-v2",
        ] {
            assert_eq!(roots[&format!("{HOME}/{path}")], "read");
        }
        for (variable, path) in [
            ("pnpm_config_cache_dir", "pnpm"),
            ("BAZELISK_HOME", "bazelisk"),
            ("UV_CACHE_DIR", "uv"),
            ("UV_TOOL_DIR", "uv-tools"),
        ] {
            assert_eq!(
                config[&format!("shell_environment_policy.set.{variable}")],
                format!("{SCRATCH}/.cache/{path}")
            );
        }
        // Assert: no proxy switch; both modes keep the root's direct network.
        assert!(!config.contains_key("features.network_proxy.enabled"));
    }
    // Assert: only write-restricted adds the repository's tmp and docs/wip and the
    // system temporary directories that `:workspace` already grants natively.
    for root in ["/repo/tmp", "/repo/docs/wip"]
        .into_iter()
        .chain(TEMPORARY_DIRECTORIES)
    {
        assert_eq!(restricted_filesystem[root], "write");
        assert!(!workspace_filesystem.contains_key(root));
    }
}

#[test]
fn mbx_writes_session_shims_without_widening_shared_shim_access() {
    for (access, name) in [
        (RouterAccess::WorkspaceWrite, "router-workspace-write"),
        (RouterAccess::WriteRestricted, "router-write-restricted"),
    ] {
        let config = profile(access).native_config();
        assert_eq!(
            config["shell_environment_policy.set.MBX_SHIMS_DIR"],
            format!("{SCRATCH}/.cache/mbx/shims")
        );
        assert_eq!(
            filesystem(&config, name)[&format!("{HOME}/Library/Caches/mbx/shims")],
            "read"
        );
    }
}

#[test]
fn workspace_write_withholds_system_temporary_directories_and_uses_short_scope_temp() {
    // Arrange
    let workspace = profile(RouterAccess::WorkspaceWrite).native_config();
    let restricted = profile(RouterAccess::WriteRestricted).native_config();

    // Act
    let workspace_filesystem = filesystem(&workspace, "router-workspace-write");
    let restricted_filesystem = filesystem(&restricted, "router-write-restricted");

    // Assert: the `:workspace` parent's temporary-directory writes become reads.
    assert_eq!(workspace_filesystem[":tmpdir"], "read");
    assert_eq!(workspace_filesystem[":slash_tmp"], "read");
    assert_eq!(workspace["shell_environment_policy.set.TMPDIR"], TEMP);
    assert_eq!(workspace_filesystem[TEMP], "write");
    assert_eq!(workspace_filesystem[SCRATCH], "write");
    // Assert: write-restricted keeps its established explicit temporary grants.
    assert!(!restricted_filesystem.contains_key(":tmpdir"));
    assert!(!restricted_filesystem.contains_key(":slash_tmp"));
    assert!(!restricted.contains_key("shell_environment_policy.set.TMPDIR"));
}

#[test]
fn executables_and_startup_files_stay_read_only_and_are_not_expected_back() {
    // Arrange
    let workspace = profile(RouterAccess::WorkspaceWrite);

    // Act
    let filesystem = filesystem(&workspace.native_config(), "router-workspace-write");

    // Assert: PATH entries and sourced files are read-only inside writable parents.
    for path in [
        ".cargo/bin",
        ".cargo/env",
        "Library/pnpm/bin",
        ".gradle/init.d",
    ] {
        assert_eq!(filesystem[&format!("{HOME}/{path}")], "read", "{path}");
    }
    assert_eq!(filesystem[&format!("{HOME}/.cargo")], "write");
    assert!(
        !workspace
            .writable_roots
            .contains(&format!("{HOME}/.cargo/bin"))
    );
}

#[test]
fn symlinked_tool_locations_are_not_granted() {
    // Arrange: a cache moved to another volume through a symlink.
    let profile = RouterSessionProfile::with_host(
        RouterAccess::WorkspaceWrite,
        Path::new("/repo"),
        Path::new(SCRATCH),
        &host(BTreeSet::from([".cache"])),
    );

    // Act
    let filesystem = filesystem(&profile.native_config(), "router-workspace-write");

    // Assert: Codex refuses a whole sandbox with a symlinked writable root.
    assert!(!filesystem.contains_key(&format!("{HOME}/.cache")));
    assert_eq!(filesystem[&format!("{HOME}/Library/Caches")], "write");
}

#[tokio::test]
async fn symlinked_components_below_home_are_detected() {
    // Arrange
    let temp_root = tempfile::tempdir().unwrap();
    let home = temp_root.path().to_owned();
    let elsewhere = home.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, home.join(".cache")).unwrap();

    // Act & assert
    assert!(has_symlinked_component(&home, ".cache/uv").await);
    assert!(!has_symlinked_component(&home, "elsewhere").await);
    assert!(!has_symlinked_component(&home, ".missing/child").await);
}

#[test]
fn native_settings_report_each_difference_from_the_requested_profile() {
    // Arrange
    let workspace = profile(RouterAccess::WorkspaceWrite);
    let mut granted = under_home(&WORKSPACE_TOOL_LOCATIONS);
    granted.push(SCRATCH.to_owned());
    granted.push(TEMP.to_owned());
    let mut with_unexpected_root = granted.clone();
    with_unexpected_root.push("/other/write-root".to_owned());
    let mut unsandboxed = native_response("router-workspace-write", &granted, true);
    unsandboxed["sandbox"]["type"] = json!("dangerFullAccess");
    // R4: native still granting the system temporary directories is a sandbox
    // difference, not silently accepted.
    let mut tmpdir_writable = native_response("router-workspace-write", &granted, true);
    tmpdir_writable["sandbox"]["excludeTmpdirEnvVar"] = json!(false);
    let mut slash_tmp_writable = native_response("router-workspace-write", &granted, true);
    slash_tmp_writable["sandbox"]["excludeSlashTmp"] = json!(false);

    // Act/assert: report exact field classes, with no native paths in the report.
    assert_eq!(
        workspace.observed_differences(&native_response("router-workspace-write", &granted, true)),
        vec![]
    );
    for (response, expected) in [
        (
            json!({}),
            vec![
                PermissionDifference::Profile,
                PermissionDifference::Sandbox,
                PermissionDifference::WritableRoots,
                PermissionDifference::Network,
            ],
        ),
        (
            native_response("router-workspace-write", &with_unexpected_root, true),
            vec![PermissionDifference::WritableRoots],
        ),
        (
            native_response("router-workspace-write", &granted, false),
            vec![PermissionDifference::Network],
        ),
        (unsandboxed, vec![PermissionDifference::Sandbox]),
        (tmpdir_writable, vec![PermissionDifference::Sandbox]),
        (slash_tmp_writable, vec![PermissionDifference::Sandbox]),
        (
            native_response("router-write-restricted", &granted, true),
            vec![PermissionDifference::Profile],
        ),
    ] {
        assert_eq!(workspace.observed_differences(&response), expected);
    }
    let mut malformed = native_response("router-workspace-write", &granted, true);
    malformed["sandbox"]["writableRoots"] = json!([123]);
    assert_eq!(
        workspace.observed_differences(&malformed),
        vec![PermissionDifference::WritableRoots]
    );
}

#[test]
fn write_restricted_expects_its_stores_work_areas_and_temporary_directories() {
    // Arrange
    let restricted = profile(RouterAccess::WriteRestricted);
    let mut granted = under_home(&RESTRICTED_TOOL_LOCATIONS);
    granted.extend(
        [SCRATCH, "/repo/tmp", "/repo/docs/wip"]
            .into_iter()
            .chain(TEMPORARY_DIRECTORIES)
            .map(str::to_owned),
    );
    let without_temporary = granted
        .iter()
        .filter(|root| !TEMPORARY_DIRECTORIES.contains(&root.as_str()))
        .cloned()
        .collect::<Vec<_>>();

    // Act & assert
    assert!(
        restricted
            .observed_differences(&native_response("router-write-restricted", &granted, true))
            .is_empty()
    );
    assert_eq!(
        restricted.observed_differences(&native_response(
            "router-write-restricted",
            &without_temporary,
            true
        )),
        vec![PermissionDifference::WritableRoots]
    );
}

#[test]
fn canonical_scratch_reports_exact_permission_differences_and_keeps_read_exceptions() {
    // Arrange: the canonical owned scratch spelling is already selected.
    let restricted = RouterSessionProfile::with_host(
        RouterAccess::WriteRestricted,
        Path::new("/repo"),
        Path::new("/private/tmp/owned/scratch/session-root"),
        &host(BTreeSet::new()),
    );
    let mut granted = under_home(&RESTRICTED_TOOL_LOCATIONS);
    granted.extend(
        [
            "/private/tmp/owned/scratch/session-root",
            "/repo/tmp",
            "/repo/docs/wip",
        ]
        .into_iter()
        .chain(TEMPORARY_DIRECTORIES)
        .map(str::to_owned),
    );
    let accepted = native_response("router-write-restricted", &granted, true);
    let mut missing_scratch = granted.clone();
    missing_scratch.retain(|root| root != "/private/tmp/owned/scratch/session-root");
    let mut extra_root = granted.clone();
    extra_root.push("/other/write-root".to_owned());
    let mut missing_network = accepted.clone();
    missing_network["sandbox"]
        .as_object_mut()
        .unwrap()
        .remove("networkAccess");

    // Act & assert: alias handling must not turn exact policy into subset matching.
    assert!(restricted.observed_differences(&accepted).is_empty());
    for rejected in [
        native_response("router-write-restricted", &missing_scratch, true),
        native_response("router-write-restricted", &extra_root, true),
        native_response("router-workspace-write", &granted, true),
        native_response("router-write-restricted", &granted, false),
        missing_network,
    ] {
        assert!(!restricted.observed_differences(&rejected).is_empty());
    }
    let filesystem = filesystem(&restricted.native_config(), "router-write-restricted");
    assert_eq!(
        filesystem["/private/tmp/owned/scratch/session-root"],
        "write"
    );
    assert!(!filesystem.contains_key("/tmp/owned/scratch/session-root"));
    assert_eq!(
        filesystem[&format!("{HOME}/Library/Caches/pnpm/dlx")],
        "read"
    );
    assert_eq!(filesystem[&format!("{HOME}/.cargo/env")], "read");
}

#[tokio::test]
async fn absent_recorded_scratch_keeps_its_original_grant_spelling() {
    // Arrange: a recorded path whose owned directory no longer exists.
    let identity = String::from(collaboration_protocol::OperationId::generate());
    let scratch = PathBuf::from(format!(
        "/tmp/router-absent-scratch-{identity}/scratch/root"
    ));
    assert!(tokio::fs::symlink_metadata(&scratch).await.is_err());

    // Act & assert: do not invent a new canonical grant on a failed lookup.
    assert_eq!(scratch_root_for_native(&scratch).await, scratch);
}
