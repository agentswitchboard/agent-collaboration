//! Central's production session calls on the real workerd link (D57, V1, V3).
use super::fixture::{ConnectedLink, Fixture, MACHINE_ID, OTHER_ORGANIZATION};
use super::receipt_frames::{EnrollmentAtApply, stored_ending_batch};
use central_link_protocol::{LinkCallRefusal, MachineLinkCloseCode};
use central_storage::{BatchOutcome, SqlValue};
use collaboration_central_conformance::fixture_link_reader::read_fixture_frame;
use collaboration_central_conformance::{
    ConformanceResult as Result,
    session_link_scenarios::{
        SessionLifecycleStage, end_an_unseen_address, expect_lapsed_session_call,
        expect_register_refusal, prepare_session_call, refuse_lapsed_session_call,
        refuse_wrong_session_target, register_end_and_ended_since, send_session_call,
        session_identity_records, session_mutation_records, session_records,
    },
};

const STAGES: [SessionLifecycleStage; 3] = [
    SessionLifecycleStage::Register,
    SessionLifecycleStage::End,
    SessionLifecycleStage::EndedSince,
];

#[tokio::test]
async fn production_link_routes_session_lifecycle_to_workerd_organization_store() -> Result<()> {
    let fixture = Fixture::with_production_dispatcher().await?;
    let observed: Result<()> = async {
        let mut link = ConnectedLink::open(&fixture).await?;
        let organization_store = fixture.runtime();
        refuse_wrong_session_target(&mut link.socket, &OTHER_ORGANIZATION.to_owned().try_into()?)
            .await?;
        end_an_unseen_address(&mut link.socket, &fixture.organization).await?;
        if !organization_store
            .read(session_records())
            .await?
            .rows
            .is_empty()
        {
            return Err("a refused call or an unseen end wrote a session".into());
        }
        let session = register_end_and_ended_since(&mut link.socket, &fixture.organization).await?;
        let rows = organization_store.read(session_records()).await?.rows;
        let expected = vec![vec![
            SqlValue::Text(session),
            SqlValue::Text("ended".into()),
            SqlValue::Text("typed-session-test".into()),
        ]];
        if rows != expected {
            return Err(format!("session lifecycle was not committed: {rows:?}").into());
        }
        link.close().await
    }
    .await;
    fixture.close().await?;
    observed
}

/// R15 through the real enrollment ending on workerd: the replacement's first
/// grant supersedes the original and stores its sessions ended in the same
/// transaction, so the successor's link lists them at once, with no End sent.
#[tokio::test]
async fn a_superseded_enrollments_sessions_are_listed_ended_without_any_end_on_workerd()
-> Result<()> {
    use super::fixture::{ORGANIZATION, approve_machine, grant, receive};
    use central_link_protocol::DataFrame;
    use collaboration_central_conformance::{
        session_link_scenarios::{expect_listed_machine_revoked, register_session},
        signin_fixtures as signed,
    };
    use fleet_contracts::MachineTokenDecision;
    use reqwest_websocket::RequestBuilderExt;

    let fixture = Fixture::with_production_dispatcher().await?;
    let observed: Result<()> = async {
        let mut link = ConnectedLink::open(&fixture).await?;
        let (session, _) = register_session(
            &mut link.socket,
            &fixture.organization,
            "superseded-session",
        )
        .await?;
        let successor = approve_machine(
            &fixture.host,
            &fixture.client,
            MACHINE_ID,
            "019f0000-0000-7000-8000-00000000cf21",
            signed::NOW_SECONDS,
        )
        .await?;
        let MachineTokenDecision::Grant {
            superseded: Some(ended),
            grant_expires_at,
            ..
        } = grant(&fixture.host, &fixture.client, &successor).await?
        else {
            return Err("the replacement's grant did not supersede the original".into());
        };
        if ended.enrollment_id != fixture.enrollment {
            return Err("the grant superseded another enrollment".into());
        }
        let rows = fixture.runtime().read(session_records()).await?.rows;
        let stored = vec![vec![
            SqlValue::Text(session.as_str().to_owned()),
            SqlValue::Text("ended".into()),
            SqlValue::Text("superseded-session".into()),
        ]];
        if rows != stored {
            return Err(format!("the superseding grant did not end the session: {rows:?}").into());
        }
        let bearer = signed::machine_token(
            ORGANIZATION,
            MACHINE_ID,
            successor.as_str(),
            signed::NOW_SECONDS,
            grant_expires_at.0,
        )?;
        let mut successor_socket = fixture
            .client
            .get(fixture.link_url(ORGANIZATION))
            .bearer_auth(bearer)
            .upgrade()
            .send()
            .await?
            .into_websocket()
            .await?;
        if !matches!(
            receive(&mut successor_socket).await?,
            DataFrame::Welcome { .. }
        ) {
            return Err("the successor's link was not welcomed".into());
        }
        expect_listed_machine_revoked(&mut successor_socket, &fixture.organization, &session)
            .await?;
        Ok(())
    }
    .await;
    fixture.close().await?;
    observed
}

#[tokio::test]
async fn production_link_refuses_all_session_calls_on_workerds_retained_revoked_socket()
-> Result<()> {
    for stage in STAGES {
        let fixture = Fixture::with_production_dispatcher().await?;
        let observed = check_revoked_socket(&fixture, stage).await;
        fixture.close().await?;
        observed?;
    }
    Ok(())
}

async fn check_revoked_socket(fixture: &Fixture, stage: SessionLifecycleStage) -> Result<()> {
    let mut link = ConnectedLink::open(fixture).await?;
    let request = prepare_session_call(&mut link.socket, &fixture.organization, stage).await?;
    let organization_store = fixture.runtime();
    let reason = EnrollmentAtApply::OwnerRevoked
        .stored_end_reason()
        .ok_or("stored revoke reason")?;
    let ending = stored_ending_batch(MACHINE_ID, fixture.enrollment.as_str(), reason)?;
    if !matches!(
        organization_store.run_batch(ending).await?,
        BatchOutcome::Applied { .. }
    ) {
        return Err("could not revoke the enrollment while retaining the original socket".into());
    }
    let before = organization_store.read(session_mutation_records()).await?;
    refuse_lapsed_session_call(&mut link.socket, &fixture.organization, request).await?;
    if organization_store
        .read(session_mutation_records())
        .await?
        .rows
        != before.rows
    {
        return Err("a revoked socket changed session records".into());
    }
    Ok(())
}

#[tokio::test]
async fn rechecks_session_authority_after_outer_restore_on_workerd() -> Result<()> {
    for cause in [MachineLinkCloseCode::Expired, MachineLinkCloseCode::Revoked] {
        for stage in STAGES {
            let fixture = Fixture::with_production_dispatcher().await?;
            let observed: Result<()> = async {
                let mut link = ConnectedLink::open(&fixture).await?;
                let request = prepare_session_call(&mut link.socket, &fixture.organization, stage).await?;
                let runtime = fixture.runtime();
                let before = runtime.read(session_mutation_records()).await?;
                let point = "beforeSessionTransaction";
                if !runtime.control::<bool>("hold-central", &point).await? {
                    return Err("could not arm the applying barrier".into());
                }
                let correlation = send_session_call(&mut link.socket, &fixture.organization, request).await?;
                tokio::select! {
                    held = runtime.control::<bool>("until-held-central", &point) => {
                        if !held? { return Err("call did not enter the applying barrier".into()); }
                    }
                    _ = read_fixture_frame(&mut link.socket, "session calls link frame")=> return Err("call replied before the applying barrier".into()),
                }
                let applying: Result<()> = async {
                    if cause == MachineLinkCloseCode::Expired {
                        super::renewal::advance(&fixture, 600).await?;
                    } else {
                        let reason = EnrollmentAtApply::OwnerRevoked.stored_end_reason().ok_or("stored revoke reason")?;
                        let ending = stored_ending_batch(MACHINE_ID, fixture.enrollment.as_str(), reason)?;
                        if !matches!(runtime.run_batch(ending).await?, BatchOutcome::Applied { .. }) {
                            return Err("held-call enrollment ending did not commit".into());
                        }
                    }
                    Ok(())
                }.await;
                let released = runtime.control::<bool>("release-central", &point).await?;
                applying?;
                if !released {
                    return Err("applying barrier did not release".into());
                }
                expect_lapsed_session_call(&mut link.socket, &correlation, cause).await?;
                if runtime.read(session_mutation_records()).await?.rows != before.rows {
                    return Err("an authority-lapsed call changed the session store".into());
                }
                Ok(())
            }.await;
            fixture.close().await?;
            observed?;
        }
    }
    Ok(())
}

#[tokio::test]
async fn workerd_central_fault_rolls_back_register_and_keeps_the_link_open() -> Result<()> {
    let fixture = Fixture::with_production_dispatcher().await?;
    let observed: Result<()> = async {
        let mut link = ConnectedLink::open(&fixture).await?;
        let store = fixture.runtime();
        let sessions = store.read(session_mutation_records()).await?;
        let identities = store.read(session_identity_records()).await?;
        if !store
            .control::<bool>("fail-registered-session-reply", &true)
            .await?
        {
            return Err("could not arm the post-write reply fault".into());
        }
        expect_register_refusal(
            &mut link.socket,
            &fixture.organization,
            LinkCallRefusal::CentralFault,
        )
        .await?;
        if store.read(session_mutation_records()).await?.rows != sessions.rows
            || store.read(session_identity_records()).await?.rows != identities.rows
        {
            return Err("CentralFault left session or actor rows behind".into());
        }
        register_end_and_ended_since(&mut link.socket, &fixture.organization).await?;
        link.close().await
    }
    .await;
    fixture.close().await?;
    observed
}
