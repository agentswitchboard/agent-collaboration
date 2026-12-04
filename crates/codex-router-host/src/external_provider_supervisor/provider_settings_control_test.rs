use super::*;

#[test]
fn unknown_setting_outcome_preserves_the_complete_public_failure() {
    let target = crate::external_provider_supervisor::tests::requester();
    let failure = setting_outcome_unknown(&target, ProviderSettingKind::Mode, "ask".to_owned());

    assert_eq!(failure.kind, ProviderSettingsFailureKind::OutcomeUnknown);
    assert!(failure.stage.is_none());
    assert_eq!(failure.target, Some(target));
    assert_eq!(failure.setting, Some(ProviderSettingName::Mode));
    assert_eq!(failure.value.as_deref(), Some("ask"));
    assert!(failure.advertised.is_empty());
    assert_eq!(
        failure.message,
        "provider setting outcome is unknown; Session remains gated"
    );
}

#[test]
fn d76_actor_classification_separates_owner_parent_delegate_and_unrelated() {
    use collaboration_protocol::{
        ProviderRequestedPolicy, ProviderWorkingDirectory, RouterAccess, SessionId,
    };
    use message_board::HumanId;

    let endpoint = crate::external_provider_supervisor::tests::requester().endpoint;
    let parent_ref = SessionRef {
        endpoint: endpoint.clone(),
        session_id: SessionId::try_from("parent-session".to_owned()).expect("parent"),
    };
    let target_ref = SessionRef {
        endpoint: endpoint.clone(),
        session_id: SessionId::try_from("delegate-session".to_owned()).expect("delegate"),
    };
    let stranger_ref = SessionRef {
        endpoint,
        session_id: SessionId::try_from("stranger-session".to_owned()).expect("stranger"),
    };
    let owner_id = HumanId::try_from("mac-owner".to_owned()).expect("owner id");
    let stranger_human_id = HumanId::try_from("other-human".to_owned()).expect("other human");
    let record = ProviderSessionRecord {
        target: target_ref.clone(),
        working_directory: ProviderWorkingDirectory::try_from("/workspace".to_owned())
            .expect("cwd"),
        created_by: ProviderIdentity::Session(parent_ref.clone()),
        approver: ProviderIdentity::Session(parent_ref.clone()),
        requested_policy: ProviderRequestedPolicy {
            access: RouterAccess::WriteRestricted,
        },
        updated_at_ms: 1,
        resume: Default::default(),
    };

    assert_eq!(
        classify_settings_actor(
            Some(&owner_id),
            &target_ref,
            &record,
            &ProviderIdentity::Human {
                human_id: owner_id.clone()
            }
        ),
        Some(SettingsAuthorityRole::Owner)
    );
    assert_eq!(
        classify_settings_actor(
            Some(&owner_id),
            &target_ref,
            &record,
            &ProviderIdentity::Session(parent_ref)
        ),
        Some(SettingsAuthorityRole::ParentOrDelegate)
    );
    assert_eq!(
        classify_settings_actor(
            Some(&owner_id),
            &target_ref,
            &record,
            &ProviderIdentity::Session(target_ref.clone())
        ),
        Some(SettingsAuthorityRole::ParentOrDelegate)
    );
    assert_eq!(
        classify_settings_actor(
            Some(&owner_id),
            &target_ref,
            &record,
            &ProviderIdentity::Session(stranger_ref)
        ),
        None
    );
    assert_eq!(
        classify_settings_actor(
            Some(&owner_id),
            &target_ref,
            &record,
            &ProviderIdentity::Human {
                human_id: stranger_human_id
            }
        ),
        None
    );
}
