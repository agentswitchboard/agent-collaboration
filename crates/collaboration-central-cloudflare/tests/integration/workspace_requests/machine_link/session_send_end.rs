use super::{ConnectedLink, Fixture, MACHINE_ID, Result};
use crate::workspace_requests::machine_link::fixture::{approve_machine, grant, receive};
use central_link_protocol::DataFrame;
use central_storage::BatchOutcome;
use collaboration_central_conformance::{
    session_link_scenarios::session_workspace_allowance_batch,
    session_send_end_scenario::{
        EndingSession, RaceFence, RaceSessionSocket, SendEndOrder, check_send_end_order,
    },
    signin_fixtures as signed,
};
use fleet_contracts::MachineTokenDecision;
use reqwest_websocket::RequestBuilderExt;
use workspace_ids::SessionRef;

const RECIPIENT_MACHINE: &str = "019f0000-0000-7000-8000-00000000e983";

#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "A socket or allowance setup failure invalidates the recipient race and sender lifetime checks."
)]
async fn workerd_orders_recipient_end_races_and_same_stream_sender_lifetime() -> Result<()> {
    for (order, ending, point, suffix) in [
        (
            SendEndOrder::SendFirst,
            EndingSession::Recipient,
            "beforeSessionTransaction",
            "send-first",
        ),
        (
            SendEndOrder::EndFirst,
            EndingSession::Recipient,
            "beforeCentralMailApplying",
            "end-first",
        ),
        (
            SendEndOrder::SendFirst,
            EndingSession::Sender,
            "beforeSessionTransaction",
            "send-before-sender-end",
        ),
        (
            SendEndOrder::EndFirst,
            EndingSession::Sender,
            "beforeCentralMailApplying",
            "sender-end-before-send",
        ),
    ] {
        let fixture = Fixture::with_production_dispatcher().await?;
        let observed: Result<()> = async {
            let store = fixture.runtime();
            let enrollment = approve_machine(
                &fixture.host,
                &fixture.client,
                RECIPIENT_MACHINE,
                "019f0000-0000-7000-8000-00000000e984",
                signed::NOW_SECONDS,
            )
            .await?;
            let MachineTokenDecision::Grant {
                grant_expires_at, ..
            } = grant(&fixture.host, &fixture.client, &enrollment).await?
            else {
                return Err("recipient's enrollment did not grant a token".into());
            };
            let token = signed::machine_token(
                fixture.organization.as_str(),
                RECIPIENT_MACHINE,
                enrollment.as_str(),
                signed::NOW_SECONDS,
                grant_expires_at.0,
            )?;
            assert!(matches!(
                store
                    .run_batch(session_workspace_allowance_batch(RECIPIENT_MACHINE))
                    .await?,
                BatchOutcome::Applied { .. }
            ));
            let mut sender = ConnectedLink::open(&fixture).await?;
            let mut recipient = fixture
                .client
                .get(fixture.link_url(fixture.organization.as_str()))
                .bearer_auth(token)
                .upgrade()
                .send()
                .await?
                .into_websocket()
                .await?;
            assert!(matches!(
                receive(&mut recipient).await?,
                DataFrame::Welcome { .. }
            ));
            check_send_end_order(
                (order, ending),
                RaceSessionSocket {
                    socket: &mut sender.socket,
                    address: SessionRef {
                        machine_id: MACHINE_ID.parse()?,
                        session_id: format!("sender-{suffix}").parse()?,
                    },
                },
                RaceSessionSocket {
                    socket: &mut recipient,
                    address: SessionRef {
                        machine_id: RECIPIENT_MACHINE.parse()?,
                        session_id: format!("recipient-{suffix}").parse()?,
                    },
                },
                &fixture.organization,
                workspace_model::Timestamp::from_timestamp(signed::NOW_SECONDS, 0)
                    .ok_or("fixture time outside range")?,
                async |statement| store.read(statement).await,
                async |phase| {
                    let command = match phase {
                        RaceFence::Arm => "hold-central",
                        RaceFence::Wait => "until-held-central",
                        RaceFence::Release => "release-central",
                    };
                    if !store.control::<bool>(command, &point).await? {
                        return Err(format!("Workerd did not apply {command} for {point}").into());
                    }
                    Ok(())
                },
            )
            .await?;

            sender.close().await
        }
        .await;
        fixture.close().await?;
        observed.map_err(|err| -> Box<dyn std::error::Error + Send + Sync> {
            format!("{suffix}: {err}").into()
        })?;
    }
    Ok(())
}
