use super::{
    AccountHarnessKind, AccountProfile, AccountProfileId, AuthProbeResult, PrincipalHealth,
    principal_health,
};
use switchboard_account_contracts::{CreditUsagePolicy, HarnessAuthMethod, ProfileAdminStatus};

#[test]
fn signed_out_depends_on_an_enrolled_principal_and_outages_stay_unavailable() {
    for harness in [
        AccountHarnessKind::Claude,
        AccountHarnessKind::Codex,
        AccountHarnessKind::Antigravity,
        AccountHarnessKind::GrokBuild,
        AccountHarnessKind::Cursor,
    ] {
        let mut profile = AccountProfile {
            profile_id: AccountProfileId::new_v7(1, [1; 10]),
            harness,
            label: "work".to_owned().try_into().unwrap(),
            owner_person_id: String::from(AccountProfileId::new_v7(2, [2; 10]))
                .parse()
                .unwrap(),
            auth_method: HarnessAuthMethod::OAuth,
            local_principal_digest: None,
            admin_status: ProfileAdminStatus::Enabled,
            principal_slot_id: None,
            credit_usage_policy: CreditUsagePolicy::Disallow,
            weekly_quota_floor_bps: None,
            created_at_ms: 1,
            updated_at_ms: 1,
        };
        assert_eq!(
            principal_health(&profile, AuthProbeResult::SignedOut),
            PrincipalHealth::SignedOut
        );
        profile.local_principal_digest = Some("fixture".to_owned().try_into().unwrap());
        assert_eq!(
            principal_health(&profile, AuthProbeResult::SignedOut),
            PrincipalHealth::ReauthRequired
        );
        assert_eq!(
            principal_health(&profile, AuthProbeResult::Unavailable),
            PrincipalHealth::Unavailable
        );
    }
}
