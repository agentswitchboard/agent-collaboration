use super::*;
use collaboration_protocol::{EndpointId, EndpointRef, SessionId, UuidIdentity};

fn session_ref(label: &str) -> SessionRef {
    SessionRef {
        endpoint: EndpointRef {
            service_id: UuidIdentity::try_from("019a0000-0000-7000-8000-000000000001".to_owned())
                .expect("service id"),
            endpoint_id: EndpointId::try_from("claude-local".to_owned()).expect("endpoint id"),
        },
        session_id: SessionId::try_from(label.to_owned()).expect("session id"),
    }
}

#[test]
fn d76_requires_owner_socket_and_configured_owner_for_human_and_full_access() {
    let owner_id = HumanId::try_from("mac-owner".to_owned()).expect("owner id");
    let other_human_id = HumanId::try_from("other-human".to_owned()).expect("other human");
    let parent = session_ref("parent-session");
    let delegate = session_ref("delegate-session");
    let stranger = session_ref("stranger-session");

    let created_by_parent = ProviderIdentity::Session(parent.clone());
    let owner_actor = ProviderIdentity::Human {
        human_id: owner_id.clone(),
    };
    let other_human_actor = ProviderIdentity::Human {
        human_id: other_human_id,
    };

    // Verified Owner over OwnerSocket can set bypassPermissions even on Parent-created session.
    let role = authorize_running_session_setting(
        SettingsTransportAuthority::OwnerSocket,
        Some(&owner_id),
        Some(ProviderKind::ClaudeCode),
        &delegate,
        &created_by_parent,
        &created_by_parent,
        &owner_actor,
        Some((ProviderSettingName::Mode, "bypassPermissions")),
    )
    .expect("Owner over OwnerSocket is authorized");
    assert_eq!(role, SettingsAuthorityRole::Owner);

    // Claimed Owner over ModelTcp MUST be refused with WrongActor (even for safe settings!).
    let tcp_bypass = authorize_running_session_setting(
        SettingsTransportAuthority::ModelTcp,
        Some(&owner_id),
        Some(ProviderKind::ClaudeCode),
        &delegate,
        &created_by_parent,
        &created_by_parent,
        &owner_actor,
        Some((ProviderSettingName::Mode, "bypassPermissions")),
    )
    .expect_err("ModelTcp must refuse Human owner bypassPermissions");
    assert_eq!(tcp_bypass.kind, ProviderSettingsFailureKind::WrongActor);

    let tcp_safe = authorize_running_session_setting(
        SettingsTransportAuthority::ModelTcp,
        Some(&owner_id),
        Some(ProviderKind::ClaudeCode),
        &delegate,
        &created_by_parent,
        &created_by_parent,
        &owner_actor,
        Some((ProviderSettingName::Mode, "plan")),
    )
    .expect_err("ModelTcp must refuse Human actor even for safe settings");
    assert_eq!(tcp_safe.kind, ProviderSettingsFailureKind::WrongActor);

    // Distinct Human who IS created_by & approver MUST NOT be promoted to Owner (neither with nor without configured_owner).
    for configured in [Some(&owner_id), None] {
        let err = authorize_running_session_setting(
            SettingsTransportAuthority::OwnerSocket,
            configured,
            Some(ProviderKind::ClaudeCode),
            &delegate,
            &other_human_actor,
            &other_human_actor,
            &other_human_actor,
            Some((ProviderSettingName::Mode, "bypassPermissions")),
        )
        .expect_err("non-owner Human creator must not be promoted to Owner");
        assert_eq!(err.kind, ProviderSettingsFailureKind::WrongActor);
    }

    // Parent and Delegate (self) are allowed safe settings on either transport, refused on bypassPermissions.
    for caller in [&parent, &delegate] {
        let actor = ProviderIdentity::Session(caller.clone());
        let ok = authorize_running_session_setting(
            SettingsTransportAuthority::ModelTcp,
            Some(&owner_id),
            Some(ProviderKind::ClaudeCode),
            &delegate,
            &created_by_parent,
            &created_by_parent,
            &actor,
            Some((ProviderSettingName::Mode, "plan")),
        )
        .expect("Parent/Delegate allowed safe mode");
        assert_eq!(ok, SettingsAuthorityRole::ParentOrDelegate);

        let refused = authorize_running_session_setting(
            SettingsTransportAuthority::OwnerSocket,
            Some(&owner_id),
            Some(ProviderKind::ClaudeCode),
            &delegate,
            &created_by_parent,
            &created_by_parent,
            &actor,
            Some((ProviderSettingName::Mode, "bypassPermissions")),
        )
        .expect_err("Parent/Delegate refused bypassPermissions");
        assert_eq!(refused.kind, ProviderSettingsFailureKind::WrongActor);
        assert_eq!(refused.message, OWNER_ONLY_FULL_ACCESS_REFUSAL);
    }

    // Unrelated session is refused with WrongActor.
    let unrelated = authorize_running_session_setting(
        SettingsTransportAuthority::OwnerSocket,
        Some(&owner_id),
        Some(ProviderKind::ClaudeCode),
        &delegate,
        &created_by_parent,
        &created_by_parent,
        &ProviderIdentity::Session(stranger),
        Some((ProviderSettingName::Model, "opus")),
    )
    .expect_err("unrelated session must be refused");
    assert_eq!(unrelated.kind, ProviderSettingsFailureKind::WrongActor);
}

#[test]
fn full_access_mode_recognizes_only_claude_bypass_permissions() {
    assert!(is_full_access_mode(
        ProviderKind::ClaudeCode,
        "bypassPermissions"
    ));
    assert!(!is_full_access_mode(ProviderKind::ClaudeCode, "plan"));
    assert!(!is_full_access_mode(
        ProviderKind::Cursor,
        "bypassPermissions"
    ));
    assert!(!is_full_access_mode(
        ProviderKind::Antigravity,
        "bypassPermissions"
    ));
}
