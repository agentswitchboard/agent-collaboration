#![deny(clippy::wildcard_enum_match_arm)]
use super::*;
use codex_router_host::WarmAccountPinGate;

#[tokio::test]
async fn warm_gate_preserves_the_exact_personal_or_commercial_door() {
    for commercial in [false, true] {
        let mut f = Fixture::new().await;
        if commercial {
            f.scope.eligibility = CredentialClass::OrgCommercial {
                organization_id: "fixture-org".into(),
                workspace_id: String::from(key(8)).parse().unwrap(),
            };
        }
        let events = Arc::new(Events::default());
        let mut runtime = f.runtime(events.clone()).await;
        if commercial {
            runtime = runtime
                .with_codex_custody_for_test(five_harness_conformance::active_codex_vault())
                .unwrap();
        }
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
        ctrl.store().save_profile(&f.profile(3)).await.unwrap();
        assert!(runtime.acquire_warm_pin(&target).await.unwrap().is_none());
        let (id, spec, _active) = runtime
            .select_and_pin_codex_session(&f.request(&[]), &session, None)
            .await
            .unwrap();
        assert_eq!(
            spec.environment
                .iter()
                .any(|(name, _)| name == "OPENAI_API_KEY"),
            commercial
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
