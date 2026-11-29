use super::*;

#[test]
fn only_cursor_requests_parameterized_model_picker() {
    for provider in ProviderKind::ALL {
        let expected = match provider {
            ProviderKind::Cursor => acp_client_runtime::ProviderModelPicker::CursorParameterized,
            ProviderKind::ClaudeCode | ProviderKind::Antigravity => {
                acp_client_runtime::ProviderModelPicker::Standard
            }
        };

        assert_eq!(built_in_provider_profile(provider).model_picker, expected);
    }
}
