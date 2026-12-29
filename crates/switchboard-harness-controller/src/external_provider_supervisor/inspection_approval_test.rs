use super::{ProviderSessionState, SessionState, catalog_view, state_tag};
use collaboration_protocol::ProviderKind;
use provider_session_machines::{
    ProviderConfigOption, ProviderConfigValue, ProviderSettingChoice, ProviderSettingKind,
    ProviderSettingsCatalog,
};
#[test]
fn only_claude_full_access_modes_require_approval() {
    let mut catalog = ProviderSettingsCatalog::default();
    catalog.modes = ["default", "acceptEdits", "plan", "bypassPermissions"]
        .into_iter()
        .map(|value| ProviderSettingChoice {
            value: value.into(),
            label: value.into(),
        })
        .collect();
    catalog.config_options = [ProviderSettingKind::Mode, ProviderSettingKind::Model]
        .into_iter()
        .map(|kind| ProviderConfigOption {
            id: format!("{kind:?}"),
            name: format!("{kind:?}"),
            category: Some(kind),
            choices: catalog.modes.clone(),
            current_value: ProviderConfigValue::Select("default".into()),
        })
        .collect();
    for provider in [
        ProviderKind::ClaudeCode,
        ProviderKind::Cursor,
        ProviderKind::Antigravity,
    ] {
        let expected = [false, false, false, provider == ProviderKind::ClaudeCode];
        let (_, modes) = super::super::session_client::choices(&catalog, Some(provider));
        assert_eq!(
            modes
                .iter()
                .map(|c| c.requires_full_access_approval)
                .collect::<Vec<_>>(),
            expected
        );
        let view = catalog_view(&catalog, None, Some(provider));
        assert_eq!(
            view.modes
                .iter()
                .map(|c| c.requires_full_access_approval)
                .collect::<Vec<_>>(),
            expected
        );
        for option in view.config_options {
            let flags = option
                .choices
                .iter()
                .map(|c| c.requires_full_access_approval)
                .collect::<Vec<_>>();
            assert_eq!(
                flags,
                if option.id == "Mode" {
                    expected
                } else {
                    [false; 4]
                }
            );
        }
    }
}
#[test]
fn inspection_wait_overrides_only_live_states() {
    assert_eq!(
        state_tag(SessionState::Running, true),
        ProviderSessionState::RequiresAction
    );
    assert_eq!(
        state_tag(SessionState::Idle, true),
        ProviderSessionState::RequiresAction
    );
    assert_eq!(
        state_tag(SessionState::Running, false),
        ProviderSessionState::Running
    );
    assert_eq!(
        state_tag(SessionState::Closed, true),
        ProviderSessionState::Closed
    );
}
