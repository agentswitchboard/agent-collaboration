use super::*;

#[test]
fn only_cursor_requests_parameterized_model_picker() {
    for provider in ProviderKind::EXTERNAL_LAUNCHES {
        let expected = match provider {
            ProviderKind::Cursor => acp_client_runtime::ProviderModelPicker::CursorParameterized,
            ProviderKind::Codex => panic!("native child in external launch list"),
            ProviderKind::ClaudeCode | ProviderKind::Antigravity => {
                acp_client_runtime::ProviderModelPicker::Standard
            }
        };

        assert_eq!(
            built_in_provider_profile(provider).unwrap().model_picker,
            expected
        );
    }
}
