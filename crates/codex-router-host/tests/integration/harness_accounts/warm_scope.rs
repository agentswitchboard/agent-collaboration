#![deny(clippy::wildcard_enum_match_arm)]
use super::*;
use codex_router_host::WarmAccountPinGate;

#[tokio::test]
async fn warm_gate_preserves_the_exact_owner_profile_for_both_native_auth_methods() {
    for auth_method in [HarnessAuthMethod::OAuth, HarnessAuthMethod::ApiKey] {
        let f = Fixture::new().await;
        let events = Arc::new(Events::default());
        let runtime = Arc::new(f.runtime(events.clone()).await);
        let pool = f.pool(&runtime);
        let session = f.record("existing", None).await;
        let target = f
            .store
            .lock()
            .await
            .session_target(&session.session_id)
            .await
            .unwrap()
            .unwrap();
        let ctrl = runtime.controller();
        let profile = AccountProfile {
            auth_method,
            ..f.profile(3)
        };
        ctrl.store().save_profile(&profile).await.unwrap();
        assert!(runtime.acquire_warm_pin(&target).await.unwrap().is_none());
        let program = pool.create(&session).await.unwrap();
        let (id, spec) = (program.profile, program.launch.codex().unwrap());
        assert_eq!(id, profile.profile_id);
        assert_eq!(
            spec.codex_home,
            f.root.join("harness-profiles").join(String::from(id))
        );
        assert!(
            spec.environment
                .iter()
                .all(|(name, _)| name != "OPENAI_API_KEY" && name != "CODEX_API_KEY")
        );
        assert!(
            spec.environment
                .iter()
                .any(|(name, value)| name == "CODEX_HOME" && value == spec.codex_home.as_os_str())
        );
        assert!(
            spec.arguments
                .iter()
                .any(|arg| arg == r#"cli_auth_credentials_store="file""#)
        );
        ctrl.store().save_profile(&f.profile(4)).await.unwrap();
        let loads = || [id, key(4)].map(|id| ctrl.load_snapshot_for(id).unwrap());
        let before = loads();
        let _warm = runtime.acquire_warm_pin(&target).await.unwrap().unwrap();
        assert_eq!(loads(), before);
        ctrl.set_admin_status(id, ProfileAdminStatus::Draining)
            .await
            .unwrap();
        assert!(runtime.acquire_warm_pin(&target).await.is_err());
        assert_eq!(loads(), before);
        assert_eq!(f.pins.pinned_profile(&session).await.unwrap(), Some(id));
        assert!(events.0.lock().unwrap().is_empty());
    }
}
