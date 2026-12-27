use super::{strip_auth_overrides, sync_settings};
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

#[test]
fn a_tool_that_the_person_denies_stays_denied_under_its_session_name() {
    let folder = tempfile::tempdir().unwrap();
    let (user, config) = (folder.path().join("user"), folder.path().join("config"));
    for path in [&user, &config] {
        std::fs::create_dir(path).unwrap();
    }
    let personal = json!({"permissions": {
        "deny": ["mcp__agent-router-session__conversation_close", "Read(.env)"],
        "ask": ["mcp__agent-router-workspace"]
    }});
    std::fs::write(user.join("settings.json"), personal.to_string()).unwrap();

    sync_settings(&user, &config).unwrap();
    let first = std::fs::read(config.join("settings.json")).unwrap();
    sync_settings(&user, &config).unwrap();

    assert_eq!(std::fs::read(config.join("settings.json")).unwrap(), first);
    let profile: serde_json::Value = serde_json::from_slice(&first).unwrap();
    assert_eq!(
        profile["permissions"]["deny"],
        json!([
            "mcp__agent-router-session__conversation_close",
            "Read(.env)",
            "mcp__router-session__conversation_close"
        ])
    );
    assert_eq!(
        profile["permissions"]["ask"],
        json!(["mcp__agent-router-workspace", "mcp__router-workspace"])
    );
}
