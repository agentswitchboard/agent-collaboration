use super::{v2_capabilities, v2_start_options};
use switchboard_session_calls::session_client::{
    ActionAvailability, AgentEndpoint, AgentLoadState, AgentMode, AgentProgram, AttachmentLimits,
    CapabilitiesResponse, Catalogue, Confirmed, SessionActions, SessionCapabilities,
    SessionChoices, StartAgent, StartOptions, StartOptionsResponse,
};

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Shipped01273AgentMode {
    id: String,
    name: String,
}

fn assert_shipped_modes(modes: &serde_json::Value) {
    let modes: Vec<Shipped01273AgentMode> = serde_json::from_value(modes.clone()).unwrap();
    assert_eq!(modes.len(), 1);
    assert_eq!(modes[0].id, "bypassPermissions");
    assert_eq!(modes[0].name, "Full access");
}

#[test]
fn shipped_0_1_273_decodes_v2_start_and_capability_modes() {
    let mode = AgentMode {
        id: "bypassPermissions".into(),
        name: "Full access".into(),
        requires_full_access_approval: true,
    };
    let expanded = serde_json::to_value(&mode).unwrap();
    assert_eq!(expanded["requiresFullAccessApproval"], true);
    assert!(serde_json::from_value::<Shipped01273AgentMode>(expanded).is_err());

    let options = StartOptions {
        agents: vec![StartAgent {
            agent_program: AgentProgram::Claude,
            endpoint: AgentEndpoint {
                service_id: "019f0000-0000-7000-8000-000000000001".into(),
                endpoint_id: "claude-local".into(),
            },
            modes: vec![mode.clone()],
            models: vec![],
            catalogue: Catalogue::LastSeen,
        }],
        folders: vec![],
        folders_truncated: false,
    };
    let yes = ActionAvailability::Yes(Confirmed);
    let capabilities = SessionCapabilities {
        current_account_label: Some("Example".into()),
        account_switch_supported: Some(true),
        agent_program: AgentProgram::Claude,
        agent_version: None,
        working_directory: None,
        state: AgentLoadState::Loaded,
        current: SessionChoices::default(),
        models: vec![],
        modes: vec![mode],
        skills: vec![],
        commands: vec![],
        skills_note: None,
        attachments: AttachmentLimits {
            media_types: vec![],
            max_bytes: 0,
            measured: false,
            max_count: 0,
        },
        can: SessionActions {
            change_settings: yes,
            fork: yes,
            compact: yes,
            find_files: yes,
            attach: yes,
        },
    };

    let start =
        serde_json::to_string(&StartOptionsResponse::Answer(v2_start_options(options))).unwrap();
    let caps = serde_json::to_string(&CapabilitiesResponse::Answer(v2_capabilities(capabilities)))
        .unwrap();

    assert!(!start.contains("requiresFullAccessApproval"), "{start}");
    assert!(!caps.contains("requiresFullAccessApproval"), "{caps}");
    let start: serde_json::Value = serde_json::from_str(&start).unwrap();
    let caps: serde_json::Value = serde_json::from_str(&caps).unwrap();
    assert!(caps.get("currentAccountLabel").is_none());
    assert!(caps.get("accountSwitchSupported").is_none());
    assert_shipped_modes(&start["agents"][0]["modes"]);
    assert_shipped_modes(&caps["modes"]);
}
