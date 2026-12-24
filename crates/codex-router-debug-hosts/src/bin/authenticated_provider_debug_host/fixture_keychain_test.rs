use super::*;
use codex_router_secret_store::{
    data_key_custody::{DataKeyCreation, DataKeyCustody},
    session_secret_sealer::{SessionSecret, SessionSecretContext, SessionSecretSealer},
};
#[tokio::test]
async fn session_secret_survives_custody_reopen() {
    let directory = tempfile::tempdir().unwrap();
    let run = directory.path();
    std::fs::create_dir(run.join("router-root")).unwrap();
    let id = "019f0000-0000-7000-8000-00000000ce01";
    let context = SessionSecretContext::new(id, id, "route-a-parent", id).unwrap();
    let sealed = {
        let custody = session_custody(run, LaunchMode::Fresh).unwrap();
        custody.load(DataKeyCreation::MayCreate).await.unwrap();
        let sealer = SessionSecretSealer::load(&custody).await.unwrap();
        sealer
            .seal(&context, &SessionSecret::copy_from("fixture").unwrap())
            .unwrap()
    };
    let custody = session_custody(run, LaunchMode::Resume).unwrap();
    let sealer = SessionSecretSealer::load(&custody).await.unwrap();
    assert!(sealer.open(&context, &sealed).unwrap().expose_secret() == "fixture");
    use std::os::unix::fs::PermissionsExt;
    let key = run.join("fixture-data-key.bin");
    assert_eq!(key.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    std::fs::set_permissions(key, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(session_custody(run, LaunchMode::Resume).is_err());
}
