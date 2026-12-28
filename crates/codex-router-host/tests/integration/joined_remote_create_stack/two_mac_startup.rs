//! Start the two enrolled Macs and their shared Central and sign-in fixtures.
use super::*;

impl TwoMacRemoteCreateStack {
    pub(in super::super) async fn start() -> Self {
        Self::start_with_options("api", None, false, false).await
    }

    pub(in super::super) async fn start_with_all_providers() -> Self {
        Self::start_with_options("api", None, false, true).await
    }

    pub(in super::super) async fn start_without_mac_vocabulary_header() -> Self {
        Self::start_with_options("api", None, true, false).await
    }

    pub(in super::super) async fn start_for_cli() -> Self {
        // The compiled client discovers tokens only beside this exact directory.
        Self::start_with_options("agent-communication", None, false, false).await
    }

    pub(in super::super) async fn start_with_admission_push(
        wake: Arc<SessionAdmissionPushWake>,
    ) -> Self {
        Self::start_with_options("api", Some(wake), false, false).await
    }

    async fn start_with_options(
        service_folder: &str,
        admission_push: Option<Arc<SessionAdmissionPushWake>>,
        drop_mac_a_vocabulary_header: bool,
        all_providers_on_mac_a: bool,
    ) -> Self {
        let clock = Arc::new(ManualClock::new(EPOCH.parse().unwrap()));
        let central = start_session_link_fixture(clock.clone()).await.unwrap();
        let runtime = central
            .host
            .central(&central.organization_id)
            .await
            .unwrap();
        for floor in [
            json!({"kind":"organization", "organizationId":ORGANIZATION, "revision":3,
                "state":"active", "permissionPolicyDigest":POLICY}),
            json!({"kind":"person", "organizationId":ORGANIZATION, "personId":OWNER,
                "subjectId":OWNER_SUBJECT, "revision":4, "state":"active"}),
        ] {
            runtime
                .deliver_authorization_revision(&serde_json::from_value(floor).unwrap())
                .await
                .unwrap();
        }
        // The Owner creates sessions only in a workspace they joined (DEL-04).
        runtime
            .runtime()
            .statement_host()
            .run_batch(session_workspace_member_batch(OWNER))
            .await
            .unwrap();
        let fixture_owner = FixturePerson {
            organization: ORGANIZATION,
            person: OWNER,
            subject: OWNER_SUBJECT,
            policy: POLICY,
            session: SESSION,
        };
        let signin =
            ApprovalSignIn::start(clock.clone(), central.origin(), fixture_owner, |now, _| {
                // Owner CreateSession requires the Owner-only `workspace:joinAny` (DEL-04).
                let mut person = Person::witnessing_owner(ORGANIZATION, now).unwrap();
                person.second_factor_at = Some(now - 30);
                client_link_bearer(&person, LinkRoute::Cli, now, 300, 600).unwrap()
            })
            .await;
        let mac_a = MacNode::start(
            &central,
            clock.clone(),
            "remote-create-mac-a",
            "019f0000-0000-7000-8000-00000000ca01",
            "019c0000-0000-7000-8000-00000000a101",
            "019c0000-0000-7000-8000-00000000e001",
            MacStartOptions {
                service_folder,
                admission_push,
                drop_vocabulary_header: drop_mac_a_vocabulary_header,
                all_providers: all_providers_on_mac_a,
            },
        )
        .await;
        let mac_b = MacNode::start(
            &central,
            clock.clone(),
            "remote-create-mac-b",
            "019f0000-0000-7000-8000-00000000cb01",
            "019c0000-0000-7000-8000-00000000b202",
            "019c0000-0000-7000-8000-00000000e002",
            MacStartOptions {
                service_folder,
                admission_push: None,
                drop_vocabulary_header: false,
                all_providers: false,
            },
        )
        .await;
        mac_b.supervisor.set_owner_human_id_for_test(
            message_board::HumanId::try_from(MAC_B_OWNER_HUMAN_ID.to_owned()).unwrap(),
        );
        Self {
            clock,
            central,
            signin,
            mac_a,
            mac_b,
            workspace_a: SESSION_WORKSPACE.parse().unwrap(),
        }
    }
}
