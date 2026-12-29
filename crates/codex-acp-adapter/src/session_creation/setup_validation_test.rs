use super::*;
use std::os::unix::fs::{PermissionsExt, symlink};

#[tokio::test]
async fn cwd_comparison_resolves_existing_directory_symlinks() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let real = root.join("real");
    let alias = root.join("alias");
    std::fs::create_dir_all(&real).unwrap();
    symlink(&real, &alias).unwrap();
    assert_eq!(
        normalized_directory(alias.to_str().unwrap()).await.unwrap(),
        normalized_directory(real.to_str().unwrap()).await.unwrap()
    );
    std::fs::remove_file(alias).unwrap();
    std::fs::remove_dir(real).unwrap();
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn cwd_comparison_resolves_the_system_tmp_symlink() {
    assert_eq!(
        normalized_directory("/tmp").await.unwrap(),
        normalized_directory("/private/tmp").await.unwrap()
    );
}

#[test]
fn scratch_metadata_is_required_private_and_scope_bound() {
    let scope = "session-00000000-0000-4000-8000-000000000099";
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("scratch").join(scope);
    std::fs::create_dir_all(&path).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(validate_scratch(path.to_str().unwrap(), scope, None).is_ok());
    assert!(validate_scratch("/tmp", scope, None).is_err());
    assert!(
        validate_scratch(
            path.to_str().unwrap(),
            "session-00000000-0000-4000-8000-000000000098",
            None
        )
        .is_err()
    );
    assert!(
        validate_scratch(
            path.to_str().unwrap(),
            scope,
            Some("00000000-0000-4000-8000-000000000099")
        )
        .is_err()
    );
}

#[test]
fn only_grant_launches_accept_central_actors() {
    for kind in [
        "central-person",
        "central-parent",
        "central-session",
        "untrusted",
    ] {
        let actor =
            serde_json::json!({"humanId":format!("{kind}:019f0000-0000-7000-8000-000000000001")});
        let params =
            serde_json::json!({"_meta":{"codexRouter":{"createdBy":actor,"approver":actor}}});
        assert!(validate_create_actors(&params, None, CreateActorPolicy::LocalSessions).is_err());
        assert_eq!(
            validate_create_actors(&params, None, CreateActorPolicy::AdmittedRemoteGrant).is_ok(),
            kind != "untrusted"
        );
    }
}

#[test]
fn omitted_mode_requests_auto_without_changing_codex_access() {
    let root = tempfile::tempdir().unwrap();
    let scope = "session-019abcde-f001-7a23-8b45-6789abcdef23";
    let scratch = root.path().join("scratch").join(scope);
    std::fs::create_dir_all(&scratch).unwrap();
    std::fs::set_permissions(&scratch, std::fs::Permissions::from_mode(0o700)).unwrap();
    let actor = serde_json::json!({
        "endpoint": {"serviceId":"019abcde-f001-7a23-8b45-6789abcdef20","endpointId":"codex-local"},
        "sessionId":"caller"
    });
    for (access, expected) in [
        ("workspace-write", RouterAccess::WorkspaceWrite),
        ("write-restricted", RouterAccess::WriteRestricted),
    ] {
        let mut params = serde_json::json!({"_meta":{"codexRouter":{
            "access":access, "createdBy":actor,"approver":actor,
            "scratchScope":scope,"scratchPath":scratch,"model":"fixture","effort":"high"
        }}});
        let choice = router_model_choice(&params, CreateActorPolicy::LocalSessions).unwrap();
        assert_eq!(choice.requested_mode, Some("auto"));
        assert_eq!(choice.access, expected);
        for mode in ["", "  ", "danger-full-access"] {
            params["_meta"]["codexRouter"]["mode"] = serde_json::json!(mode);
            assert!(router_model_choice(&params, CreateActorPolicy::LocalSessions).is_err());
        }
    }
}
