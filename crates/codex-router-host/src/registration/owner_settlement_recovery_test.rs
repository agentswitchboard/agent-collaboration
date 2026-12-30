use super::*;

#[tokio::test]
async fn lost_settlement_reports_unknown_without_promising_a_gate() {
    let rig = Rig::new(load_script).await;
    let old = rig.restore().await;
    old.preparation_fixture
        .arm_panics(&[Cut::BeforeTake, Cut::Settlement]);

    let failure = rig
        .host
        .settings_set(ProviderSettingsSetRequest {
            target: rig.target.clone(),
            actor: rig.target.clone().into(),
            setting: ProviderSettingName::Model,
            value: "new".into(),
            full_access_approval_id: None,
        })
        .await
        .unwrap_err();

    let replacement = rig.owner();
    assert_ne!(
        old.registered_for_test().address,
        replacement.registered_for_test().address
    );
    assert!(!replacement.snapshots().borrow().settings_block_input);
    assert_eq!(
        failure,
        collaboration_protocol::ProviderSettingsFailure {
            kind: Failure::OutcomeUnknown,
            stage: None,
            target: Some(rig.target.clone()),
            setting: Some(ProviderSettingName::Model),
            value: Some("new".into()),
            advertised: Vec::new(),
            message:
                "session controller stopped before the setting change settled; outcome is unknown"
                    .into(),
        }
    );
    rig.finish().await;
}
