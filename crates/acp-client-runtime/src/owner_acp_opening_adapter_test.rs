//! The ACP adapter owns both the session catalogue and the wire request.
use super::super::reply_envelopes_tests::fixture_session;
use super::*;
use std::collections::BTreeMap;
use switchboard_harness_contracts::{
    LoadAttempt, ObservedSetting, OwnerSetting, ProviderConfigOption, ProviderConfigValue,
    ProviderSettingChoice, ProviderSettingKind, ProviderSettingsCatalogRecord, RunAttempt,
    SessionGeneration, SettingApplication, SettingEvidence, SettingValueId,
};
use uuid::Uuid;

#[tokio::test]
async fn owner_acp_opening_adapter_accepts_the_new_catalogue_and_reports_confirmed_mode() {
    let mut session = fixture_session().await;
    session.capabilities.supports_modes = true;
    session.capabilities.supports_load = true;
    let catalogue = Arc::new(ProviderSettingsCatalogRecord {
        current_mode: Some("plan".into()),
        modes: vec![ProviderSettingChoice {
            value: "plan".into(),
            label: "Plan".into(),
        }],
        ..Default::default()
    });
    assert_ne!(session.catalog().current_mode, catalogue.current_mode);

    let report = AcpOpening::accept_catalogue(
        &mut session,
        AcceptedRunSettings {
            catalogue: Arc::clone(&catalogue),
            router_auto_requested: false,
        },
        Vec::new(),
    );

    assert_eq!(&**session.catalog(), catalogue.as_ref());
    assert_eq!(
        report.capabilities,
        CapabilityReport {
            modes: true,
            load: true,
            ..Default::default()
        }
    );
    assert_eq!(
        report.settings,
        SessionSettings {
            mode: Some("plan".into()),
            ..Default::default()
        }
    );
    assert_eq!(
        report.observed,
        BTreeMap::from([(
            ProviderSettingKind::Mode,
            SettingEvidence {
                value: ObservedSetting::Confirmed(SettingValueId("plan".into())),
                cause: None,
            }
        )])
    );
}

fn plan_setting(
    kind: ProviderSettingKind,
    value: &str,
) -> Result<OwnerSettingWirePlan, LifecycleRefusal> {
    let generation = SessionGeneration::from_number(1);
    let catalogue = Arc::new(ProviderSettingsCatalogRecord {
        config_options: vec![ProviderConfigOption {
            id: "speed".into(),
            name: "Speed".into(),
            category: Some(ProviderSettingKind::Fast),
            current_value: ProviderConfigValue::Boolean(true),
            choices: Vec::new(),
        }],
        ..Default::default()
    });
    let attempt = SettingAttempt {
        restore: RunAttempt {
            generation,
            attempt: LoadAttempt(Uuid::now_v7()),
        },
        setting: OwnerSetting {
            change: RunAttempt {
                generation,
                attempt: SettingApplication(Uuid::now_v7()),
            },
            kind,
        },
        value: SettingValueId(value.into()),
        catalogue,
    };
    AcpOpening::plan_setting_put_back("restore-session".into(), attempt, None)
}

#[test]
fn owner_acp_opening_adapter_plans_the_advertised_boolean_setter() {
    let plan = plan_setting(ProviderSettingKind::Fast, "off").expect("advertised fast option");
    assert_eq!(plan.message.method(), "session/set_config_option");
    let params = plan.message.params();
    assert_eq!(
        params.get("sessionId"),
        Some(&serde_json::json!("restore-session"))
    );
    assert_eq!(params.get("configId"), Some(&serde_json::json!("speed")));
    assert_eq!(params.get("value"), Some(&serde_json::json!(false)));
}

#[test]
fn owner_acp_opening_adapter_distinguishes_invalid_selection_from_missing_setter() {
    assert_eq!(
        plan_setting(ProviderSettingKind::Fast, "turbo").err(),
        Some(LifecycleRefusal::SettingValueNotOffered)
    );
    assert_eq!(
        plan_setting(ProviderSettingKind::Mode, "plan").err(),
        Some(LifecycleRefusal::SettingSetterUnavailable)
    );
}

#[test]
fn owner_acp_opening_adapter_maps_missing_catalogue_and_other_wire_failures_to_encoding() {
    // A SettingAttempt always carries its catalogue. Exercise the remaining
    // refusals directly at the conversion used by plan_setting_put_back.
    for reason in [
        WorkOfferRefusal::SettingCatalogueUnavailable,
        WorkOfferRefusal::PreparationFailed,
        WorkOfferRefusal::RouteUnavailable,
        WorkOfferRefusal::RouteClosing,
        WorkOfferRefusal::WorkDoesNotFitAuthorization,
        WorkOfferRefusal::OtherAuthorizationOffered,
        WorkOfferRefusal::AuthorizationSequenceOnRecord,
    ] {
        assert_eq!(
            restore_setting_refusal(reason),
            LifecycleRefusal::Encoding,
            "{reason:?}"
        );
    }
}
