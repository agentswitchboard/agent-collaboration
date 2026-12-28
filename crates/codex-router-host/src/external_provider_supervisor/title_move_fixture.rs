use super::*;
/// The Owner authorizes moving the session to a second enrolled Mac, and
/// that Mac claims it over its own work link. The first Mac is not told to
/// do anything. Returns the session's new attachment generation.
pub(super) async fn move_to_second_mac(
    central: &MachineLinkFixture,
    clock: &ManualClock,
    session: &CentralSessionId,
) -> AttachmentGeneration {
    let organization = &central.organization_id;
    let (enrollment, bearer) = central
        .grant_machine(MACHINE_B, &uuid_key(0xd22f1))
        .await
        .unwrap();
    central.allow_session_workspace(MACHINE_B).await.unwrap();
    let mut owner = connect_owner(central, clock).await;
    let mut second_mac = connect_machine(central, &bearer).await;
    let request = AuthorizeSessionReattachment {
        operation_id: uuid_key(0xd22f2).parse().unwrap(),
        central_session_id: session.clone(),
        target_machine_id: MACHINE_B.parse().unwrap(),
        target_enrollment_id: enrollment.try_into().unwrap(),
        target_agent_session_id: MOVED_SESSION.parse().unwrap(),
        expected_attachment_generation: AttachmentGeneration::INITIAL,
    };
    let authorized = call_person_reattach_auth(&mut owner, organization, request, 0xd22f3)
        .await
        .unwrap();
    let AuthorizeSessionReattachmentReply::Authorized {
        authorization_id, ..
    } = unwrap_auth_reply(authorized, organization).unwrap()
    else {
        panic!("the Owner must be able to authorize the move");
    };
    let reattached = reattach_raw(
        &mut second_mac,
        organization,
        authorization_id,
        MOVED_SESSION,
        0xd22f4,
    )
    .await
    .unwrap();
    let ReattachSessionReply::Reattached {
        attachment_generation,
        ..
    } = reattached
    else {
        panic!("the second Mac must claim the session: {reattached:?}");
    };
    attachment_generation
}

/// The Owner's own Person link, with a fresh second factor.
pub(super) async fn connect_owner(central: &MachineLinkFixture, clock: &ManualClock) -> WebSocket {
    let now = clock.utc_now().timestamp();
    let owner = owner_with_fresh_2fa(&central.organization_id, now).unwrap();
    let bearer = client_link_bearer(&owner, LinkRoute::Cli, now, 300, 600).unwrap();
    central
        .client()
        .unwrap()
        .get(format!(
            "{}/v1/organizations/{}/ws/cli",
            central.origin(),
            central.organization_id.as_str()
        ))
        .upgrade()
        .protocols(["switchboard.v1".to_owned(), format!("bearer.{bearer}")])
        .send()
        .await
        .unwrap()
        .into_websocket()
        .await
        .unwrap()
}

/// A second Mac's work link, after Central's welcome.
pub(super) async fn connect_machine(central: &MachineLinkFixture, bearer: &str) -> WebSocket {
    let mut socket = central
        .client()
        .unwrap()
        .get(central.url(central.organization_id.as_str()))
        .bearer_auth(bearer)
        .upgrade()
        .send()
        .await
        .unwrap()
        .into_websocket()
        .await
        .unwrap();
    assert!(matches!(
        receive_frame(&mut socket).await.unwrap(),
        LinkFrame::Data(DataFrame::Welcome { .. })
    ));
    socket
}

/// The Owner, signed in with a fresh second factor and the Owner's
/// `workspace:joinAny`.
pub(super) async fn owner_sign_in(
    central: &MachineLinkFixture,
    clock: Arc<ManualClock>,
) -> ApprovalSignIn {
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
    ApprovalSignIn::start(
        clock,
        central.origin(),
        FixturePerson {
            organization: ORGANIZATION,
            person: OWNER,
            subject: OWNER_SUBJECT,
            policy: POLICY,
            session: SIGNIN_SESSION,
        },
        |now, _| {
            let mut person = Person::owner(ORGANIZATION, now).unwrap();
            person.second_factor_at = Some(now - 30);
            person.permissions.push("workspace:joinAny".to_owned());
            client_link_bearer(&person, LinkRoute::Cli, now, 300, 600).unwrap()
        },
    )
    .await
}

pub(super) async fn join_session_workspace(person: &mut PersonLinkClient) {
    let joined = person
        .workspace_membership(WorkspaceMembershipRequest::JoinWorkspaceAsOwner {
            operation_id: "019f0000-0000-7000-8000-00000000cf72".parse().unwrap(),
            workspace_id: SESSION_WORKSPACE.parse().unwrap(),
        })
        .await
        .unwrap();
    assert!(
        matches!(
            joined,
            WorkspaceMembershipOutcome::Reply(WorkspaceMembershipReply::Member { .. })
        ),
        "{joined:?}"
    );
}

/// Waits, bounded by Person link calls, until the person's session list shows
/// `title` for `session`. Each attempt is a full answered list call.
pub(super) async fn until_listed(
    person: &mut PersonLinkClient,
    session: &CentralSessionId,
    title: &str,
) {
    for _ in 0..PERSON_READ_ATTEMPTS {
        let sessions = person.list_sessions(None).await.unwrap();
        if sessions.iter().any(|listed| {
            &listed.central_session_id == session
                && listed.title.as_ref().map(SessionTitle::as_str) == Some(title)
        }) {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!("the person never read the title {title:?} within {PERSON_READ_ATTEMPTS} list calls");
}

pub(super) fn stored(title: &str, title_seq: i64) -> Vec<Vec<SqlValue>> {
    vec![vec![
        SqlValue::Text(title.to_owned()),
        SqlValue::Integer(title_seq.try_into().unwrap()),
    ]]
}

pub(super) async fn stored_title(
    central: &MachineLinkFixture,
    session: &CentralSessionId,
) -> Vec<Vec<SqlValue>> {
    central
        .host
        .central(&central.organization_id)
        .await
        .unwrap()
        .runtime()
        .statement_host()
        .read(Statement {
            sql: "SELECT title, title_seq FROM actor_machine_sessions WHERE central_session_id=?",
            args: vec![SqlValue::Text(session.as_str().to_owned())],
        })
        .await
        .unwrap()
        .rows
}
