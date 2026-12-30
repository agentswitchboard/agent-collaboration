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
fn codex_requires_authority_for_bypass_and_unknown_modes() {
    assert_eq!(full_access_mode(ProviderKind::Codex), None);
    for mode in [
        "full-access",
        "danger-full-access",
        "never",
        "new-unrecognized-mode",
    ] {
        assert!(is_full_access_mode(ProviderKind::Codex, mode));
    }
    for mode in [
        "read-only",
        "workspace-write",
        "on-request",
        "default",
        "plan",
    ] {
        assert!(!is_full_access_mode(ProviderKind::Codex, mode));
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
        FullAccessApproval::NotPresented,
    )
    .expect("Owner over OwnerSocket is authorized");
    assert_eq!(role, SettingsDecision::Apply(SettingsAuthorityRole::Owner));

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
        FullAccessApproval::NotPresented,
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
        FullAccessApproval::NotPresented,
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
            FullAccessApproval::NotPresented,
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
            FullAccessApproval::NotPresented,
        )
        .expect("Parent/Delegate allowed safe mode");
        assert_eq!(
            ok,
            SettingsDecision::Apply(SettingsAuthorityRole::ParentOrDelegate)
        );

        let refused = authorize_running_session_setting(
            SettingsTransportAuthority::OwnerSocket,
            Some(&owner_id),
            Some(ProviderKind::ClaudeCode),
            &delegate,
            &created_by_parent,
            &created_by_parent,
            &actor,
            Some((ProviderSettingName::Mode, "bypassPermissions")),
            FullAccessApproval::NotPresented,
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
        FullAccessApproval::NotPresented,
    )
    .expect_err("unrelated session must be refused");
    assert_eq!(unrelated.kind, ProviderSettingsFailureKind::WrongActor);
}

/// D119, P1: a presented approval makes a full-access mode depend on using it
/// at Central first, for every authorized actor; it never lets an actor in
/// that may not change the session, and it changes nothing for safe settings.
#[test]
fn a_presented_full_access_approval_must_be_used_first_and_admits_no_stranger() {
    let owner_id = HumanId::try_from("mac-owner".to_owned()).expect("owner id");
    let parent = session_ref("parent-session");
    let delegate = session_ref("delegate-session");
    let created_by_parent = ProviderIdentity::Session(parent.clone());
    let owner_actor = ProviderIdentity::Human {
        human_id: owner_id.clone(),
    };
    let decide = |actor: &ProviderIdentity, transport, setting| {
        authorize_running_session_setting(
            transport,
            Some(&owner_id),
            Some(ProviderKind::ClaudeCode),
            &delegate,
            &created_by_parent,
            &created_by_parent,
            actor,
            setting,
            FullAccessApproval::Presented,
        )
        .map_err(Box::new)
    };
    let bypass = Some((ProviderSettingName::Mode, "bypassPermissions"));
    for caller in [&parent, &delegate] {
        let actor = ProviderIdentity::Session(caller.clone());
        assert_eq!(
            decide(&actor, SettingsTransportAuthority::ModelTcp, bypass).expect("approved"),
            SettingsDecision::ApplyAfterApprovalUsed(SettingsAuthorityRole::ParentOrDelegate)
        );
        // A safe setting ignores the approval.
        assert_eq!(
            decide(
                &actor,
                SettingsTransportAuthority::ModelTcp,
                Some((ProviderSettingName::Mode, "plan"))
            )
            .expect("safe"),
            SettingsDecision::Apply(SettingsAuthorityRole::ParentOrDelegate)
        );
    }
    // The Owner who presents an approval uses it too.
    assert_eq!(
        decide(
            &owner_actor,
            SettingsTransportAuthority::OwnerSocket,
            bypass
        )
        .expect("owner"),
        SettingsDecision::ApplyAfterApprovalUsed(SettingsAuthorityRole::Owner)
    );
    // An unrelated session, or a claimed Owner over TCP, is refused before any use.
    for (actor, transport) in [
        (
            ProviderIdentity::Session(session_ref("stranger-session")),
            SettingsTransportAuthority::OwnerSocket,
        ),
        (owner_actor, SettingsTransportAuthority::ModelTcp),
    ] {
        let refused = decide(&actor, transport, bypass).expect_err("stranger");
        assert_eq!(refused.kind, ProviderSettingsFailureKind::WrongActor);
    }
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

#[test]
fn ticket_owner_never_spends_an_approval_or_borrows_session_authority() {
    let owner = HumanId::try_from("mac-owner".to_owned()).unwrap();
    let human = ProviderIdentity::Human {
        human_id: owner.clone(),
    };
    let other = ProviderIdentity::try_human("other".into()).unwrap();
    let target = session_ref("delegate");
    let parent = ProviderIdentity::Session(session_ref("parent"));
    for approval in [
        FullAccessApproval::Presented,
        FullAccessApproval::NotPresented,
    ] {
        for (setting, value, safe) in [
            (ProviderSettingName::Mode, "bypassPermissions", false),
            (ProviderSettingName::Mode, "plan", true),
            (ProviderSettingName::Model, "model", true),
            (ProviderSettingName::Effort, "medium", true),
        ] {
            for configured in [None, Some(&owner)] {
                for actor in [
                    &human,
                    &other,
                    &parent,
                    &ProviderIdentity::Session(target.clone()),
                ] {
                    let decision = authorize_running_session_setting(
                        SettingsTransportAuthority::WorkspaceTicketOwner,
                        configured,
                        Some(ProviderKind::ClaudeCode),
                        &target,
                        &parent,
                        &parent,
                        actor,
                        Some((setting, value)),
                        approval,
                    );
                    if safe && configured.is_some() && actor == &human {
                        assert_eq!(
                            decision,
                            Ok(SettingsDecision::Apply(SettingsAuthorityRole::Owner))
                        );
                    } else {
                        assert_eq!(
                            decision.unwrap_err().kind,
                            ProviderSettingsFailureKind::WrongActor
                        );
                    }
                }
            }
        }
    }
}
