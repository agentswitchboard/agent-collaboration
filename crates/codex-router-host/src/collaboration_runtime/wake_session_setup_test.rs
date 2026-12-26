async fn enroll_wake_mac(
    central: &MachineLinkFixture,
    parent: &Path,
    clock: Arc<ManualClock>,
) -> EnrolledFixtureMac {
    EnrolledFixtureMac::enroll(
        parent,
        "wake-mac",
        clock,
        central.organization_id.as_str().parse().unwrap(),
        |machine| async move {
            let (enrollment, bearer) = central
                .grant_machine(machine.as_str(), "019f0000-0000-7000-8000-00000000cd21")
                .await
                .unwrap();
            central
                .allow_session_workspace(machine.as_str())
                .await
                .unwrap();
            (
                enrollment.parse().unwrap(),
                switchboard_machine_enrollment::SecretValue::new(bearer).unwrap(),
            )
        },
    )
    .await
}

fn provider_session(root: &Path, target: SessionRef, clock: &ManualClock) -> ProviderSessionRecord {
    ProviderSessionRecord {
        account_profile_id: None,
        desired_state: Default::default(),
        antigravity_account_id: None,
        working_directory: root.display().to_string().try_into().unwrap(),
        requested_policy: ProviderRequestedPolicy {
            access: RouterAccess::WriteRestricted,
        },
        created_by: target.clone().into(),
        approver: target.clone().into(),
        target,
        updated_at_ms: clock.utc_now().timestamp_millis(),
        resume: Default::default(),
    }
}
