use super::{
    Notice, Notification, ProviderSettingKind, SettingObservation, SettingValueId, Settings,
};
use hegel::generators as gs;
use serde_json::json;
fn plan() -> Settings {
    serde_json::from_value(json!({"sessionId":"example","model":"haiku","permissionMode":"plan","models":[
 {"value":"sonnet","displayName":"Sonnet","supportedEffortLevels":["low","high"]},{"value":"haiku","displayName":"Haiku"}]})).unwrap()
}
#[test]
fn plan_model_follows_main_agent_and_not_its_children_or_aggregate_usage() {
    hegel::Hegel::new(|case|{
 let mut settings=plan();
 let count=case.draw(gs::integers::<u8>().min_value(1).max_value(16));
 let usage=match case.draw(gs::integers::<u8>().max_value(3)){
 0=>json!({"haiku":{}}),1=>json!({"haiku":{},"sonnet":{}}),2=>json!({"sonnet":{},"haiku":{}}),_=>json!({})
 };
 let mut main=vec![Notification{method:Notice::Init,params:json!({"model":"sonnet","effort":"low","permissionMode":"plan"})},
 Notification{method:Notice::Assistant,params:json!({"parent_tool_use_id":null,"message":{"model":"sonnet"}})}];
 for id in 0..count{
 main.push(Notification{method:Notice::Assistant,params:json!({"parent_tool_use_id":format!("tool-{id}"),"message":{"model":"haiku"}})});
 }
 main.push(Notification{method:Notice::Result,params:json!({"modelUsage":usage})});
 for event in main{
 settings.reconcile(&event);
 let effective=settings.catalogue().to_session_settings();
 assert_eq!(effective.model.as_deref(),Some("sonnet"));
 assert_eq!(effective.mode.as_deref(),Some("plan"));
 }
 assert!(settings.reconcile(&Notification{method:Notice::Assistant,params:json!({"parent_tool_use_id":null,"message":{"model":"opus"}})}));
 assert_eq!(settings.catalogue().effective_settings().model.as_deref(),Some("opus"));
 }).settings(hegel::Settings::new().test_cases(300)).run();
}
#[test]
fn default_reset_is_selectable_and_unconfirmed_effort_does_not_replace_current() {
    let mut settings = plan();
    settings.model = "sonnet".into();
    assert!(
        settings
            .catalogue()
            .unavailable_selection(ProviderSettingKind::Effort, "default")
            .is_none()
    );
    settings.effort = Some("high".into());
    assert_eq!(
        settings.apply(
            ProviderSettingKind::Effort,
            &json!({"applied":false,"value":"default"})
        ),
        SettingObservation::Unknown
    );
    assert_eq!(settings.effort.as_deref(), Some("high"));
    assert_eq!(
        settings.apply(
            ProviderSettingKind::Effort,
            &json!({"applied":true,"value":"default"})
        ),
        SettingObservation::Applied(SettingValueId("default".into()))
    );
    assert_eq!(settings.effort.as_deref(), Some("default"));
}

#[test]
fn claude_sdk_capabilities_enable_images_and_embedded_files_without_audio() {
    let report = super::capabilities().prompt_content;
    assert!(report.image);
    assert!(report.embedded_context);
    assert!(!report.audio);
}

#[test]
fn placeholder_models_leave_the_real_selection_effort_and_fast_options_intact() {
    let mut settings: Settings = serde_json::from_value(json!({
        "sessionId":"example","model":"sonnet","permissionMode":"auto","fastModeState":"off",
        "models":[{"value":"sonnet","displayName":"Sonnet","supportedEffortLevels":["low","high"],"supportsFastMode":true}]
    })).unwrap();
    let before = settings.catalogue().into_record();
    for name in ["<synthetic>", "<other>"] {
        let assistant = Notification {
            method: Notice::Assistant,
            params: json!({"parent_tool_use_id":null,"message":{"model":name}}),
        };
        let result = Notification {
            method: Notice::Result,
            params: json!({"is_error":true,"api_error_status":401,"modelUsage":{(name):{}}}),
        };
        assert!(!settings.reconcile(&assistant));
        assert!(!settings.reconcile(&result));
        assert_eq!(settings.catalogue().into_record(), before);
        let mut unresolved = settings.clone();
        unresolved.model.clear();
        assert!(!unresolved.reconcile(&result));
        assert!(unresolved.model.is_empty());
        let mixed = Notification {
            method: Notice::Result,
            params: json!({"modelUsage":{(name):{},"haiku":{}}}),
        };
        assert!(unresolved.reconcile(&mixed));
        assert_eq!(unresolved.model, "haiku");
        assert_eq!(
            settings.confirm(
                ProviderSettingKind::Model,
                &json!({"applied":true,"value":name})
            ),
            SettingObservation::Unknown
        );
        assert_eq!(settings.catalogue().into_record(), before);
    }
}

#[test]
fn claude_advertises_cancellable_router_queueing() {
    assert_eq!(
        super::capabilities().queue,
        Some(session_event_model::QueueSupport {
            kind: session_event_model::QueueCapability::Router,
            can_cancel: true,
        })
    );
}
