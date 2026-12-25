use acp_client_runtime::ProviderBehavior;
use acp_provider_adapters::{ClaudeAcpBehavior, ClaudeSkillSource, CursorAcpBehavior};
use serde_json::json;
// R23, E13: a connection auth update carries only kind/label; silence differs from logout.
#[test]
fn connection_auth_status_drops_private_fields_and_preserves_absence() {
    use session_event_model::ProviderAuthStatus;
    let claude = ClaudeAcpBehavior::new(ClaudeSkillSource::Annotated);
    let decode_connection_auth_status =
        |params| claude.decode_connection_auth_status("_auth/status_update", &params);
    let payload = json!({"authStatus":{"kind":"none","label":"No login"}});
    assert!(
        CursorAcpBehavior
            .decode_connection_auth_status("_auth/status_update", &payload)
            .is_none()
    );
    assert!(
        claude
            .decode_connection_auth_status("other/status", &payload)
            .is_none()
    );
    let report = session_event_model::CapabilityReport::default();
    assert_eq!(report.auth_status, ProviderAuthStatus::NotReported);
    let account = decode_connection_auth_status(json!({
        "authStatus": {"kind":"account","label":"Signed in", "account":{"email":"private@example.invalid"}, "vendor":"private-vendor"}
    }))
    .expect("decode account status");
    assert_eq!(
        account,
        ProviderAuthStatus::Account {
            label: "Signed in".into()
        }
    );
    let encoded = serde_json::to_value(&account).expect("encode sanitized status");
    assert_eq!(encoded, json!({"kind":"account","label":"Signed in"}));
    let decoded: ProviderAuthStatus = serde_json::from_value(encoded).expect("round trip status");
    assert_eq!(decoded, account);
    let logged_out = decode_connection_auth_status(json!({
        "authStatus":{"kind":"none","label":"No login"}
    }))
    .expect("decode logout");
    assert_eq!(logged_out, ProviderAuthStatus::LoggedOut);
    assert_ne!(logged_out, report.auth_status);
}
