use super::*;
use std::os::unix::fs::{PermissionsExt, symlink};

#[tokio::test]
async fn cwd_comparison_resolves_existing_directory_symlinks() {
    let root = std::env::temp_dir().join(format!("acp-cwd-alias-{}", std::process::id()));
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
    std::fs::remove_dir(root).unwrap();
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
    let path = std::env::temp_dir().join("scratch").join(scope);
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
