use super::strip_auth_overrides;
use serde_json::json;

#[test]
fn settings_preserve_model_choices_and_remove_only_explicit_auth_overrides() {
    let mut settings = json!({
        "apiKeyHelper": "fixture helper",
        "env": {
            "ANTHROPIC_API_KEY":"ambient-key",
            "ANTHROPIC_AUTH_TOKEN":"ambient-token",
            "ANTHROPIC_BASE_URL":"http://127.0.0.1:9",
            "ANTHROPIC_CUSTOM_HEADERS":"ambient-header",
            "ANTHROPIC_MODEL":"default",
            "ANTHROPIC_SMALL_FAST_MODEL":"fast",
            "ANTHROPIC_DEFAULT_SONNET_MODEL":"sonnet",
            "ANTHROPIC_CUSTOM":"future",
            "UNRELATED":"keep"
        },
        "permissions":{"allow":["Read"]}
    });

    strip_auth_overrides(settings.as_object_mut().unwrap()).unwrap();

    assert_eq!(
        settings,
        json!({
            "env":{
                "ANTHROPIC_MODEL":"default",
                "ANTHROPIC_SMALL_FAST_MODEL":"fast",
                "ANTHROPIC_DEFAULT_SONNET_MODEL":"sonnet",
                "ANTHROPIC_CUSTOM":"future",
                "UNRELATED":"keep"
            },
            "permissions":{"allow":["Read"]}
        })
    );
}
