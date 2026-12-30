//! Central's production session calls on the real workerd link (D57, V1, V3).
use super::fixture::{ConnectedLink, Fixture, MACHINE_ID, OTHER_ORGANIZATION};
use super::receipt_frames::{EnrollmentAtApply, stored_ending_batch};
#[path = "session_send_end.rs"]
mod send_end;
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

#[tokio::test]
async fn workerd_protects_live_session_mail_and_retained_answers() -> Result<()> {
    let fixture = Fixture::with_production_dispatcher().await?;
    let observed = async {
        let mut link = ConnectedLink::open(&fixture).await?;
        let store = fixture.runtime();
        collaboration_central_conformance::session_admission_scenarios::check_live_session_admission(
            &mut link.socket,
            &fixture.organization,
            MACHINE_ID.parse()?,
            workspace_model::Timestamp::from_timestamp(collaboration_central_conformance::signin_fixtures::NOW_SECONDS, 0)
                .ok_or("fixture time outside range")?,
            async |statement| store.read(statement).await,
        ).await?;
        link.close().await
    }.await;
    fixture.close().await?;
    observed
}

#[tokio::test]
async fn workerd_confirms_session_proof_only_at_admission() -> Result<()> {
    let fixture = Fixture::with_production_dispatcher().await?;
    let observed = async {
        let mut link = ConnectedLink::open(&fixture).await?;
        let store = fixture.runtime();
        collaboration_central_conformance::session_admission_scenarios::check_confirmation_boundary(
            &mut link.socket,
            &fixture.organization,
            MACHINE_ID.parse()?,
            workspace_model::Timestamp::from_timestamp(collaboration_central_conformance::signin_fixtures::NOW_SECONDS, 0)
                .ok_or("fixture time outside range")?,
            async |statement| store.read(statement).await,
            async |batch| store.run_batch(batch).await,
        ).await?;
        link.close().await
    }.await;
    fixture.close().await?;
    observed
}

#[tokio::test]
async fn workerd_contains_missing_creator_on_one_machine_link() {
    let fixture = Fixture::with_production_dispatcher()
        .await
        .expect("start Worker fixture");
    let observed: Result<()> = async {
        let mut link = ConnectedLink::open(&fixture).await?;
        let store = fixture.runtime();
        collaboration_central_conformance::workspace_enrichment_scenario::check_missing_creator(
            &mut link.socket,
            &fixture.organization,
            MACHINE_ID.parse()?,
            async |statement| store.read(statement).await,
            async |workspace, statement| store.inspect_workspace(workspace, statement).await,
            async |workspace, batch| store.workspace_batch(workspace, batch).await,
            async || store.control("display-read-counts", &()).await,
        )
        .await?;
        use collaboration_central_conformance::workspace_enrichment_scenario::{
            ReadStages, check_read_faults,
        };
        use fleet_runtime::WorkspaceReadStage::{Caller, Confirmation, Identity, Items, Standing};
        check_read_faults(
            &mut link.socket,
            &fixture.organization,
            MACHINE_ID.parse()?,
            ReadStages {
                caller: Caller,
                workspace: fleet_runtime::WorkspaceReadStage::Workspace,
                items: Items,
                confirmation: Confirmation,
                identity: Identity,
                standing: Standing,
            },
            async |stage, failure| {
                assert!(
                    store
                        .control::<bool>("workspace-read-failure", &(stage, failure))
                        .await?
                );
                Ok(())
            },
            async |statement| store.read(statement).await,
        )
        .await?;
        collaboration_central_conformance::workspace_enrichment_scenario::check_historical_names(
            &mut link.socket,
            &fixture.organization,
            MACHINE_ID.parse()?,
            async |batch| store.run_batch(batch).await,
        )
        .await?;
        link.close().await?;
        collaboration_central_conformance::workspace_enrichment_scenario::check_display_warnings(
            &fixture.host.captured_logs().join("\n"),
        );
        Ok(())
    }
    .await;
    fixture.close().await.expect("close Worker fixture");
    observed.expect("Worker scenario");
}

#[tokio::test]
async fn workerd_preserves_canonical_actor_history_after_end() -> Result<()> {
    let fixture = Fixture::with_production_dispatcher().await?;
    let observed = async {
        let mut link = ConnectedLink::open(&fixture).await?;
        let store = fixture.runtime();
        collaboration_central_conformance::session_actor_history_scenario::check_canonical_actor_history(
            &mut link.socket,
            &fixture.organization,
            MACHINE_ID.parse()?,
            async |statement| store.read(statement).await,
            async |workspace, statement| store.inspect_workspace(workspace, statement).await,
        ).await?;
        link.close().await
    }.await;
    fixture.close().await?;
    observed
}

#[tokio::test]
async fn workerd_checks_live_wake_and_schedule_recipients() -> Result<()> {
    let fixture = Fixture::with_production_dispatcher().await?;
    let observed = async {
        let mut link = ConnectedLink::open(&fixture).await?;
        let store = fixture.runtime();
        collaboration_central_conformance::session_recipient_timer_scenarios::check_live_timer_recipients(
            &mut link.socket, &fixture.organization, MACHINE_ID.parse()?,
            workspace_model::Timestamp::from_timestamp(collaboration_central_conformance::signin_fixtures::NOW_SECONDS, 0)
                .ok_or("fixture time outside range")?,
            async |statement| store.read(statement).await,
            async |batch| store.run_batch(batch).await,
        ).await?;
        link.close().await
    }.await;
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
        session_link_scenarios::{expect_not_listed_ended, register_session},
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
            SqlValue::Text("detached".into()),
            SqlValue::Text("superseded-session".into()),
        ]];
        if rows != stored {
            return Err(format!("the superseding grant did not detach the session: {rows:?}").into());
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
            .header(
                central_link_protocol::MAC_VOCABULARY_HEADER,
                central_link_protocol::MacVocabulary::CURRENT.header_value(),
            )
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
        expect_not_listed_ended(&mut successor_socket, &fixture.organization, &session)
            .await?;
        collaboration_central_conformance::session_recipient_timer_scenarios::check_replaced_schedule_recipient(
            &mut successor_socket, &fixture.organization, MACHINE_ID.parse()?,
            workspace_model::Timestamp::from_timestamp(signed::NOW_SECONDS, 0)
                .ok_or("fixture time outside range")?,
            async |statement| fixture.runtime().read(statement).await,
        ).await?;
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
async fn workerd_retires_old_register_before_replacement_welcome_and_unseen_end() -> Result<()> {
    use super::fixture::send;
    use central_link_protocol::{
        CentralLinkRpc, CorrelationId, DataFrame, session_lifecycle_rpc::RegisterFleetSessionRpc,
    };
    use collaboration_central_conformance::{
        machine_link_boundary::expect_close,
        session_link_scenarios::{register, register_session},
    };
    use fleet_identity_protocol::EndFleetSessionReply;
    use fleet_rpc::Envelope;

    let fixture = Fixture::with_production_dispatcher().await?;
    let observed = async {
        let mut original = ConnectedLink::open(&fixture).await?;
        let runtime = fixture.runtime();
        let before_sessions = runtime.read(session_mutation_records()).await?.rows;
        let before_identities = runtime.read(session_identity_records()).await?.rows;
        let applying = "beforeSessionTransaction";
        let welcome = "beforeMachineLinkWelcome";
        let old_agent = "displaced-before-workerd-apply";
        let old_correlation: CorrelationId = "019f0000-0000-7000-8000-00000000cf51".parse()?;
        let handled: u64 = runtime
            .control(
                "hold-engine",
                &serde_json::json!({"point": "afterMachineFrameHandled", "key": old_correlation}),
            )
            .await?;
        if !runtime.control::<bool>("hold-central", &applying).await? {
            return Err("could not hold the old Register before application".into());
        }
        send(
            &mut original.socket,
            &DataFrame::CallCentral {
                correlation_id: old_correlation,
                request: Box::new(RegisterFleetSessionRpc::request(Envelope {
                    target: fixture.organization.clone(),
                    body: register(old_agent)?,
                })),
            },
        )
        .await?;
        tokio::select! {
            held = runtime.control::<bool>("until-held-central", &applying) => {
                if !held? { return Err("old Register did not reach the applying barrier".into()); }
            }
            _ = read_fixture_frame(&mut original.socket, "old Register before replacement") => {
                return Err("old Register answered before the applying barrier".into());
            }
        }
        if !runtime.control::<bool>("hold-central", &welcome).await? {
            return Err("could not hold the replacement Welcome".into());
        }

        let (replacement, old_close): (Result<ConnectedLink>, Result<()>) =
            futures_util::join!(ConnectedLink::open(&fixture), async {
                if !runtime
                    .control::<bool>("until-held-central", &welcome)
                    .await?
                {
                    return Err("replacement did not reach the Welcome barrier".into());
                }
                let old_close = expect_close(&mut original.socket, 1000).await;
                if !runtime.control::<bool>("release-central", &welcome).await? {
                    return Err("replacement Welcome did not release".into());
                }
                old_close.map_err(|error| {
                    format!(
                        "the original socket was not retired before replacement Welcome: {error}"
                    )
                    .into()
                })
            });
        let ending: Result<ConnectedLink> = async {
            old_close?;
            let mut replacement = replacement?;
            if end_workerd_address(&fixture, &mut replacement, old_agent).await?
                != (EndFleetSessionReply::NoSuchSession {})
            {
                return Err(
                    "replacement End did not answer NoSuchSession for the held address".into(),
                );
            }
            if runtime.read(session_mutation_records()).await?.rows != before_sessions
                || runtime.read(session_identity_records()).await?.rows != before_identities
            {
                return Err(
                    "replacement End wrote a session or an identity for an unseen address".into(),
                );
            }
            Ok(replacement)
        }
        .await;
        if !runtime
            .control::<bool>("release-central", &applying)
            .await?
        {
            return Err("the old Register applying barrier did not release".into());
        }
        let mut replacement = ending?;
        if !runtime
            .control::<bool>("until-held-engine", &handled)
            .await?
        {
            return Err("the old Register handler did not finish".into());
        }
        let after_sessions = runtime.read(session_mutation_records()).await;
        let after_identities = runtime.read(session_identity_records()).await;
        if !runtime.control::<bool>("release-engine", &handled).await? {
            return Err("the old Register handler checkpoint did not release".into());
        }
        if after_sessions?.rows != before_sessions || after_identities?.rows != before_identities {
            return Err(
                "the displaced Register wrote after replacement End answered NoSuchSession".into(),
            );
        }

        let control_agent = "allowed-workerd-replacement";
        let (control_id, _) = register_session(
            &mut replacement.socket,
            &fixture.organization,
            control_agent,
        )
        .await?;
        fixture.host.c2_evict(&fixture.organization).await?;
        let reopened = runtime.read(session_records()).await?.rows;
        if reopened
            != vec![vec![
                SqlValue::Text(control_id.as_str().to_owned()),
                SqlValue::Text("active".into()),
                SqlValue::Text(control_agent.into()),
            ]]
        {
            return Err(format!(
                "the owning store reopened with unexpected sessions: {reopened:?}"
            )
            .into());
        }
        replacement.close().await
    }
    .await;
    fixture.close().await?;
    observed
}

#[tokio::test]
async fn workerd_replacement_end_settles_a_committed_register_after_discarding_its_answer()
-> Result<()> {
    use collaboration_central_conformance::session_link_scenarios::register_session;
    use fleet_identity_protocol::{EndFleetSessionReply, EndedSessionCause, SessionSettlement};

    let fixture = Fixture::with_production_dispatcher().await?;
    let observed = async {
        let mut original = ConnectedLink::open(&fixture).await?;
        let runtime = fixture.runtime();
        let agent_id = "workerd-register-with-discarded-answer";
        // Consume the correlated wire reply at the test's transport boundary.
        // The caller of End receives only the original agent address.
        register_session(&mut original.socket, &fixture.organization, agent_id)
            .await
            .map(drop)?;
        let active = runtime.read(session_records()).await?.rows;
        let [row] = active.as_slice() else {
            return Err("expected exactly one committed Register row".into());
        };
        let [
            SqlValue::Text(stored_id),
            SqlValue::Text(state),
            SqlValue::Text(agent),
        ] = row.as_slice()
        else {
            return Err("unexpected persisted Register row shape".into());
        };
        if state != "active" || agent != agent_id {
            return Err(
                "Workerd did not commit the active address before the discarded reply".into(),
            );
        }

        let mut replacement = ConnectedLink::open(&fixture).await?;
        if !matches!(end_workerd_address(&fixture, &mut replacement, agent_id).await?,
            EndFleetSessionReply::Settled {
                central_session_id, address,
                settlement: SessionSettlement::Ended { cause: EndedSessionCause::GivenUp {}, .. },
            } if central_session_id.as_str() == stored_id
                && address.machine_id.as_str() == MACHINE_ID
                && address.session_id.as_str() == agent_id
        ) {
            return Err("replacement End did not settle the committed address as GivenUp".into());
        }
        fixture.host.c2_evict(&fixture.organization).await?;
        let reopened = runtime.read(session_records()).await?.rows;
        if reopened
            != vec![vec![
                SqlValue::Text(stored_id.clone()),
                SqlValue::Text("ended".into()),
                SqlValue::Text(agent_id.into()),
            ]]
        {
            return Err(format!(
                "the replacement settlement did not survive Workerd reopen: {reopened:?}"
            )
            .into());
        }
        replacement.close().await
    }
    .await;
    fixture.close().await?;
    observed
}

async fn end_workerd_address(
    fixture: &Fixture,
    link: &mut ConnectedLink,
    agent_id: &str,
) -> Result<fleet_identity_protocol::EndFleetSessionReply> {
    use super::fixture::receive;
    use central_link_protocol::{
        CentralLinkRpc, DataFrame, TypedCallResult, session_lifecycle_rpc::EndFleetSessionRpc,
    };
    use collaboration_central_conformance::session_link_scenarios::SessionLinkCall;
    use fleet_identity_protocol::{EndFleetSession, EndSessionTarget, RouterEndCause};

    let correlation = send_session_call(
        &mut link.socket,
        &fixture.organization,
        SessionLinkCall::End(EndFleetSession {
            target: EndSessionTarget::Address {
                agent_session_id: agent_id.parse()?,
            },
            cause: RouterEndCause::GivenUp {},
        }),
    )
    .await?;
    let DataFrame::CentralCallReply {
        correlation_id,
        result,
    } = receive(&mut link.socket).await?
    else {
        return Err("replacement did not receive a typed End answer".into());
    };
    let TypedCallResult::Answered { reply } = *result else {
        return Err("replacement End was refused".into());
    };
    EndFleetSessionRpc::take_reply(reply)
        .filter(|answer| correlation_id == correlation && answer.target == fixture.organization)
        .map(|answer| answer.body)
        .ok_or_else(|| {
            "replacement End answer did not match the correlation and organization".into()
        })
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
