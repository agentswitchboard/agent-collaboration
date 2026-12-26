use super::{ProviderSessionRecord, ProviderSessionResumeInputs, RecordedAccountProfileId};
use crate::SessionStoreError::InvalidRecord;
use collaboration_protocol::{ProviderIdentity, ProviderRequestedPolicy, RouterAccess, SessionRef};
use serde_json::json;

#[test]
fn only_antigravity_may_hold_the_older_pool_id_and_all_records_require_nonnegative_time() {
    let mut record = session_record("antigravity-local", "session").unwrap();
    assert!(record.is_legacy_unpinned_antigravity());
    // A session on a managed account names it in `account_profile_id` alone.
    record.account_profile_id = Some(
        "019abcde-f001-7a23-8b45-6789abcdef22"
            .to_owned()
            .try_into()
            .unwrap(),
    );
    assert_eq!(record.validate(), Ok(()));
    record.antigravity_account_id = Some(uuid::Uuid::nil());
    assert_eq!(record.validate_common(), Err(InvalidRecord));
    record.antigravity_account_id = Some("019abcde-f001-7a23-8b45-6789abcdef21".parse().unwrap());
    assert_eq!(record.validate(), Ok(()));
    record.target.endpoint.endpoint_id = "claude-local".to_owned().try_into().unwrap();
    assert_eq!(record.validate(), Err(InvalidRecord));
    record.antigravity_account_id = None;
    assert_eq!(record.validate(), Ok(()));
    record.updated_at_ms = -1;
    assert_eq!(record.validate(), Err(InvalidRecord));
}

#[test]
fn a_recorded_account_is_a_canonical_version_7_id_and_nothing_else() {
    let canonical = "019abcde-f001-7a23-8b45-6789abcdef21";
    let id: uuid::Uuid = canonical.parse().unwrap();
    let recorded = RecordedAccountProfileId::try_from(canonical.to_owned()).unwrap();
    assert_eq!(RecordedAccountProfileId::try_from(id), Ok(recorded));
    assert_eq!(recorded.as_uuid(), id);
    assert_eq!(String::from(recorded), canonical);
    for raw in [
        "",
        "invalid",
        "019ABCDE-F001-7A23-8B45-6789ABCDEF21",
        "019abcdef0017a238b456789abcdef21",
        "019abcde-f001-4a23-8b45-6789abcdef21",
        "019abcde-f001-7a23-cb45-6789abcdef21",
    ] {
        assert_eq!(
            RecordedAccountProfileId::try_from(raw.to_owned()),
            Err(InvalidRecord),
            "{raw}"
        );
    }
    for id in [
        uuid::Uuid::nil(),
        "019abcde-f001-4a23-8b45-6789abcdef21".parse().unwrap(),
        "019abcde-f001-7a23-cb45-6789abcdef21".parse().unwrap(),
    ] {
        assert_eq!(RecordedAccountProfileId::try_from(id), Err(InvalidRecord));
    }
}

fn session_record(
    endpoint: &str,
    agent_session_id: &str,
) -> Result<ProviderSessionRecord, Box<dyn std::error::Error>> {
    let target: SessionRef = serde_json::from_value(json!({
        "endpoint": { "endpointId": endpoint, "serviceId": "019abcde-f001-7a23-8b45-6789abcdef20" },
        "sessionId": agent_session_id,
    }))?;
    let authority: ProviderIdentity = serde_json::from_value(json!({"humanId": "fixture-owner"}))?;
    Ok(ProviderSessionRecord {
        account_profile_id: None,
        desired_state: Default::default(),
        antigravity_account_id: None,
        target,
        working_directory: "/fixture/project".to_owned().try_into()?,
        requested_policy: ProviderRequestedPolicy {
            access: RouterAccess::WriteRestricted,
        },
        created_by: authority.clone(),
        approver: authority,
        updated_at_ms: 10,
        resume: ProviderSessionResumeInputs::default(),
    })
}

#[test]
fn grok_is_local_but_unknown_endpoints_are_rejected() {
    let grok = session_record("grok-local", "local").unwrap();
    let unknown = session_record("unknown-local", "local").unwrap();
    assert_eq!(grok.validate(), Ok(()));
    assert_eq!(unknown.validate_common(), Err(InvalidRecord));
}

#[test]
fn closed_requires_a_nonnegative_timestamp() {
    let mut record = session_record("claude-local", "session").unwrap();
    for closed_at_ms in [-1, 0, 1, i64::MAX] {
        record.desired_state = super::SessionDesiredState::Closed { closed_at_ms };
        assert_eq!(
            record.validate(),
            if closed_at_ms < 0 {
                Err(InvalidRecord)
            } else {
                Ok(())
            }
        );
    }
}
