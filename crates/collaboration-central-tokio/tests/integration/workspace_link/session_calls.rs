//! Central's production session calls on the real Tokio link (D57, V1, V3).
use super::fixture::{
    Fixture, INSTALLATION, OTHER_ORG, await_welcome_backlog_read, receive, signed_clock,
};
use super::receipt_frames::{EnrollmentAtApply, stored_ending_batch};
use super::typed_calls::connect;
use central_link_protocol::{DataFrame, LinkCallRefusal, LinkFrame, MachineLinkCloseCode};
use central_storage::{BatchOutcome, SqlValue};
use collaboration_central_conformance::fixture_link_reader::read_fixture_frame;
use collaboration_central_conformance::{
    ConformanceResult as Result,
    session_link_scenarios::{
        SessionLifecycleStage, SessionLinkCall, end_an_unseen_address, expect_lapsed_session_call,
        expect_not_listed_ended, expect_register_refusal, prepare_session_call,
        refuse_lapsed_session_call, refuse_wrong_session_target, register_end_and_ended_since,
        register_session, send_session_call, session_identity_records, session_mutation_records,
        session_records,
    },
};
use collaboration_central_tokio::test_support::start_session_link_fixture;
use reqwest_websocket::RequestBuilderExt;

#[path = "session_send_end.rs"]
mod send_end;
#[path = "session_socket_fence.rs"]
mod socket_fence;

const STAGES: [SessionLifecycleStage; 3] = [
    SessionLifecycleStage::Register,
    SessionLifecycleStage::End,
    SessionLifecycleStage::EndedSince,
];

#[tokio::test]
async fn production_link_routes_session_lifecycle_to_tokio_organization_store() -> Result<()> {
    let fixture = start_session_link_fixture(signed_clock()?).await?;
    let observed: Result<()> = async {
        let mut socket = connect(&fixture).await?;
        let owner = fixture.host.central(&fixture.organization_id).await?;
        let organization_store = owner.runtime().statement_host();
        refuse_wrong_session_target(&mut socket, &OTHER_ORG.to_owned().try_into()?).await?;
        end_an_unseen_address(&mut socket, &fixture.organization_id).await?;
        if !organization_store
            .read(session_records())
            .await?
            .rows
            .is_empty()
        {
            return Err("a refused call or an unseen end wrote a session".into());
        }
        let session = register_end_and_ended_since(&mut socket, &fixture.organization_id).await?;
        let rows = organization_store.read(session_records()).await?.rows;
        let expected = vec![vec![
            SqlValue::Text(session),
            SqlValue::Text("ended".into()),
            SqlValue::Text("typed-session-test".into()),
        ]];
        if rows != expected {
            return Err(format!("session lifecycle was not committed: {rows:?}").into());
        }
        Ok(())
    }
    .await;
    fixture.close().await?;
    observed
}

#[tokio::test]
async fn tokio_protects_live_session_mail_and_retained_answers() -> Result<()> {
    let fixture = start_session_link_fixture(signed_clock()?).await?;
    let observed = async {
        let mut socket = connect(&fixture).await?;
        let owner = fixture.host.central(&fixture.organization_id).await?;
        let store = owner.runtime().statement_host();
        collaboration_central_conformance::session_admission_scenarios::check_live_session_admission(
            &mut socket,
            &fixture.organization_id,
            INSTALLATION.parse()?,
            workspace_model::Timestamp::from_timestamp(collaboration_central_conformance::signin_fixtures::NOW_SECONDS, 0)
                .ok_or("fixture time outside range")?,
            async |statement| store.read(statement).await,
        ).await
    }.await;
    fixture.close().await?;
    observed
}

#[tokio::test]
async fn tokio_confirms_session_proof_only_at_admission() -> Result<()> {
    let fixture = start_session_link_fixture(signed_clock()?).await?;
    let observed = async {
        let mut socket = connect(&fixture).await?;
        let owner = fixture.host.central(&fixture.organization_id).await?;
        let store = owner.runtime().statement_host();
        collaboration_central_conformance::session_admission_scenarios::check_confirmation_boundary(
            &mut socket,
            &fixture.organization_id,
            INSTALLATION.parse()?,
            owner.runtime().now()?,
            async |statement| store.read(statement).await,
            async |batch| store.run_batch(batch).await,
        )
        .await
    }
    .await;
    fixture.close().await?;
    observed
}

#[tokio::test]
async fn tokio_contains_missing_creator_on_one_machine_link() -> Result<()> {
    #[derive(Clone, Default)]
    struct Captured(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);
    impl std::io::Write for Captured {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0
                .lock()
                .map_err(|_| std::io::Error::other("log capture poisoned"))?
                .extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let output = Captured::default();
    let writer = output.clone();
    let _logs = tracing::subscriber::set_default(
        tracing_subscriber::fmt()
            .json()
            .without_time()
            .with_ansi(false)
            .with_writer(move || writer.clone())
            .finish(),
    );
    let fixture = start_session_link_fixture(signed_clock()?).await?;
    let observed: Result<()> = async {
        let mut socket = connect(&fixture).await?;
        let owner = fixture.host.central(&fixture.organization_id).await?;
        let runtime = owner.runtime();
        collaboration_central_conformance::workspace_enrichment_scenario::check_missing_creator(
            &mut socket,
            &fixture.organization_id,
            INSTALLATION.parse()?,
            async |statement| runtime.statement_host().read(statement).await,
            async |workspace, statement| runtime.inspect_workspace(workspace, statement).await,
            async |workspace, batch| runtime.batch_workspace(workspace, batch).await,
            async || {
                let (writes, alarms) = runtime.statement_host().batch_counts();
                let (loan_writes, loan_alarms) = runtime
                    .statement_host()
                    .approval_write_probe()
                    .write_and_alarm_counts();
                Ok([
                    writes,
                    runtime.test_faults().standing_reads(),
                    alarms,
                    loan_writes,
                    loan_alarms,
                ])
            },
        )
        .await?;
        use collaboration_central_conformance::workspace_enrichment_scenario::{
            ReadStages, check_read_faults,
        };
        use fleet_runtime::WorkspaceReadStage::{Caller, Confirmation, Identity, Items, Standing};
        check_read_faults(
            &mut socket,
            &fixture.organization_id,
            INSTALLATION.parse()?,
            ReadStages {
                caller: Caller,
                workspace: fleet_runtime::WorkspaceReadStage::Workspace,
                items: Items,
                confirmation: Confirmation,
                identity: Identity,
                standing: Standing,
            },
            async |stage, failure| {
                runtime.test_faults().arm_workspace_failure(stage, failure);
                Ok(())
            },
            async |statement| runtime.statement_host().read(statement).await,
        )
        .await?;
        collaboration_central_conformance::workspace_enrichment_scenario::check_historical_names(
            &mut socket,
            &fixture.organization_id,
            INSTALLATION.parse()?,
            async |batch| runtime.statement_host().run_batch(batch).await,
        )
        .await?;
        let logs = String::from_utf8(output.0.lock().map_err(|_| "log capture poisoned")?.clone())?;
        collaboration_central_conformance::workspace_enrichment_scenario::check_display_warnings(
            &logs,
        );
        Ok(())
    }
    .await;
    fixture.close().await?;
    observed
}

#[tokio::test]
async fn tokio_preserves_canonical_actor_history_after_end() -> Result<()> {
    let fixture = start_session_link_fixture(signed_clock()?).await?;
    let observed = async {
        let mut socket = connect(&fixture).await?;
        let owner = fixture.host.central(&fixture.organization_id).await?;
        let runtime = owner.runtime();
        collaboration_central_conformance::session_actor_history_scenario::check_canonical_actor_history(
            &mut socket,
            &fixture.organization_id,
            INSTALLATION.parse()?,
            async |statement| runtime.statement_host().read(statement).await,
            async |workspace, statement| runtime.inspect_workspace(workspace, statement).await,
        ).await
    }.await;
    fixture.close().await?;
    observed
}

#[tokio::test]
async fn tokio_checks_live_wake_and_schedule_recipients() -> Result<()> {
    let fixture = start_session_link_fixture(signed_clock()?).await?;
    let observed = async {
        let mut socket = connect(&fixture).await?;
        let owner = fixture.host.central(&fixture.organization_id).await?;
        collaboration_central_conformance::session_recipient_timer_scenarios::check_live_timer_recipients(
            &mut socket, &fixture.organization_id, INSTALLATION.parse()?,
            owner.runtime().now()?,
            async |statement| owner.runtime().statement_host().read(statement).await,
            async |batch| owner.runtime().statement_host().run_batch(batch).await,
        ).await
    }.await;
    fixture.close().await?;
    observed
}

/// R15 through the real enrollment ending: a replacement enrollment's first
/// grant supersedes the original, and that same transaction stores the
/// original's sessions ended, so the successor's link lists them at once,
/// with no End sent.
#[tokio::test]
async fn a_superseded_enrollments_sessions_are_listed_ended_without_any_end() -> Result<()> {
    let fixture = start_session_link_fixture(signed_clock()?).await?;
    let observed: Result<()> = async {
        let mut socket = connect(&fixture).await?;
        let (session, _) =
            register_session(&mut socket, &fixture.organization_id, "superseded-session").await?;
        let successor = fixture
            .approve_machine(INSTALLATION, "019f0000-0000-7000-8000-00000000cd21")
            .await?;
        let bearer = fixture
            .grant_machine_token(INSTALLATION, &successor)
            .await?;

        let owner = fixture.host.central(&fixture.organization_id).await?;
        let rows = owner
            .runtime()
            .statement_host()
            .read(session_records())
            .await?
            .rows;
        let stored = vec![vec![
            SqlValue::Text(session.as_str().to_owned()),
            SqlValue::Text("detached".into()),
            SqlValue::Text("superseded-session".into()),
        ]];
        if rows != stored {
            return Err(format!("the superseding grant did not detach the session: {rows:?}").into());
        }
        let mut successor_socket = fixture
            .client()?
            .get(fixture.url(fixture.organization_id.as_str()))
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
            LinkFrame::Data(DataFrame::Welcome { .. })
        ) {
            return Err("the successor's link was not welcomed".into());
        }
        expect_not_listed_ended(&mut successor_socket, &fixture.organization_id, &session)
            .await?;
        collaboration_central_conformance::session_recipient_timer_scenarios::check_replaced_schedule_recipient(
            &mut successor_socket, &fixture.organization_id, INSTALLATION.parse()?,
            owner.runtime().now()?,
            async |statement| owner.runtime().statement_host().read(statement).await,
        ).await?;
        Ok(())
    }
    .await;
    fixture.close().await?;
    observed
}

#[tokio::test]
async fn production_link_refuses_all_session_calls_on_tokios_retained_revoked_socket() -> Result<()>
{
    for stage in STAGES {
        let fixture = start_session_link_fixture(signed_clock()?).await?;
        let observed = check_revoked_socket(&fixture, stage).await;
        fixture.close().await?;
        observed?;
    }
    Ok(())
}

async fn check_revoked_socket(fixture: &Fixture, stage: SessionLifecycleStage) -> Result<()> {
    let mut socket = connect(fixture).await?;
    let request = prepare_session_call(&mut socket, &fixture.organization_id, stage).await?;
    // The socket is retained only if its welcome backlog read is over before
    // the revocation commits; that read would otherwise close it.
    await_welcome_backlog_read(&mut socket).await?;
    let owner = fixture.host.central(&fixture.organization_id).await?;
    let organization_store = owner.runtime().statement_host();
    {
        let _turn = owner.runtime().take_central_turn().await;
        let reason = EnrollmentAtApply::OwnerRevoked
            .stored_end_reason()
            .ok_or("stored revoke reason")?;
        let ending = stored_ending_batch(INSTALLATION, fixture.enrollment_id.as_str(), reason)?;
        if !matches!(
            organization_store.run_batch(ending).await?,
            BatchOutcome::Applied { .. }
        ) {
            return Err(
                "could not revoke the enrollment while retaining the original socket".into(),
            );
        }
    }
    let before = organization_store.read(session_mutation_records()).await?;
    refuse_lapsed_session_call(&mut socket, &fixture.organization_id, request).await?;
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
async fn rechecks_session_authority_after_outer_restore_on_tokio() -> Result<()> {
    use fleet_runtime::PausePoint;

    for cause in [MachineLinkCloseCode::Expired, MachineLinkCloseCode::Revoked] {
        for stage in STAGES {
            let fixture = start_session_link_fixture(signed_clock()?).await?;
            let observed: Result<()> = async {
                let mut socket = connect(&fixture).await?;
                let request = prepare_session_call(&mut socket, &fixture.organization_id, stage).await?;
                let owner = fixture.host.central(&fixture.organization_id).await?;
                let store = owner.runtime().statement_host();
                let before = store.read(session_mutation_records()).await?;
                let mut hold = owner.runtime().pause_points().hold_central(PausePoint::BeforeSessionTransaction);
                let correlation = send_session_call(&mut socket, &fixture.organization_id, request).await?;
                tokio::select! {
                    () = hold.until_held() => {},
                    _ = read_fixture_frame(&mut socket, "session calls link frame")=> return Err("call replied before the transaction barrier".into()),
                }
                if cause == MachineLinkCloseCode::Expired {
                    fixture.clock.advance(std::time::Duration::from_secs(600))?;
                } else {
                    // Retain the physical socket so the refusal is observable.
                    let reason = EnrollmentAtApply::OwnerRevoked.stored_end_reason().ok_or("stored revoke reason")?;
                    let ending = stored_ending_batch(INSTALLATION, fixture.enrollment_id.as_str(), reason)?;
                    if !matches!(store.run_batch(ending).await?, BatchOutcome::Applied { .. }) {
                        return Err("held-call enrollment ending did not commit".into());
                    }
                }
                hold.release();
                expect_lapsed_session_call(&mut socket, &correlation, cause).await?;
                if store.read(session_mutation_records()).await?.rows != before.rows {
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
async fn tokio_central_fault_rolls_back_register_and_keeps_the_link_open() -> Result<()> {
    let fixture = start_session_link_fixture(signed_clock()?).await?;
    let observed: Result<()> = async {
        let mut socket = connect(&fixture).await?;
        let owner = fixture.host.central(&fixture.organization_id).await?;
        let store = owner.runtime().statement_host();
        let sessions = store.read(session_mutation_records()).await?;
        let identities = store.read(session_identity_records()).await?;
        store.fail_next_registered_session_reply();
        expect_register_refusal(
            &mut socket,
            &fixture.organization_id,
            LinkCallRefusal::CentralFault,
        )
        .await?;
        if store.read(session_mutation_records()).await?.rows != sessions.rows
            || store.read(session_identity_records()).await?.rows != identities.rows
        {
            return Err("CentralFault left session or actor rows behind".into());
        }
        register_end_and_ended_since(&mut socket, &fixture.organization_id).await?;
        Ok(())
    }
    .await;
    fixture.close().await?;
    observed
}

#[tokio::test]
async fn tokio_wrong_target_refuses_before_the_failing_lender() -> Result<()> {
    use reqwest_websocket::Message;
    let fixture = start_session_link_fixture(signed_clock()?).await?;
    let observed: Result<()> = async {
        let mut socket = connect(&fixture).await?;
        let owner = fixture.host.central(&fixture.organization_id).await?;
        owner.runtime().statement_host().fail_next_session_loan();
        expect_register_refusal(&mut socket, &OTHER_ORG.to_owned().try_into()?, LinkCallRefusal::WrongTarget).await?;
        send_session_call(&mut socket, &fixture.organization_id, SessionLinkCall::Register).await?;
        if !matches!(read_fixture_frame(&mut socket, "session calls link frame").await?, Some(Ok(Message::Close { code, .. })) if u16::from(code) == 1011) {
            return Err("matching target did not reach the still-armed transaction fault".into());
        }
        Ok(())
    }.await;
    fixture.close().await?;
    observed
}
