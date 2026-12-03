use super::{DataFrame, INSTALLATION, LinkFrame, Result, connect, receive, signed_clock};
use central_storage::BatchOutcome;
use collaboration_central_conformance::{
    session_link_scenarios::session_workspace_allowance_batch,
    session_send_end_scenario::{RaceFence, RaceSessionSocket, SendEndOrder, check_send_end_order},
};
use collaboration_central_tokio::test_support::start_session_link_fixture;
use fleet_runtime::PausePoint;
use reqwest_websocket::RequestBuilderExt;
use workspace_ids::SessionRef;

const RECIPIENT_MACHINE: &str = "019f0000-0000-7000-8000-00000000e981";

#[tokio::test]
async fn tokio_orders_direct_send_and_recipient_end_in_both_held_orders() -> Result<()> {
    for (order, point, suffix) in [
        (
            SendEndOrder::SendFirst,
            PausePoint::BeforeSessionTransaction,
            "send-first",
        ),
        (
            SendEndOrder::EndFirst,
            PausePoint::BeforeCentralMailApplying,
            "end-first",
        ),
    ] {
        let fixture = start_session_link_fixture(signed_clock()?).await?;
        let observed: Result<()> = async {
            let owner = fixture.host.central(&fixture.organization_id).await?;
            let runtime = owner.runtime();
            let enrollment = fixture
                .approve_machine(RECIPIENT_MACHINE, "019f0000-0000-7000-8000-00000000e982")
                .await?;
            let token = fixture
                .grant_machine_token(RECIPIENT_MACHINE, &enrollment)
                .await?;
            assert!(matches!(
                runtime
                    .statement_host()
                    .run_batch(session_workspace_allowance_batch(RECIPIENT_MACHINE))
                    .await?,
                BatchOutcome::Applied { .. }
            ));
            let mut sender = connect(&fixture).await?;
            let mut recipient = fixture
                .client()?
                .get(fixture.url(fixture.organization_id.as_str()))
                .bearer_auth(token)
                .upgrade()
                .send()
                .await?
                .into_websocket()
                .await?;
            assert!(matches!(
                receive(&mut recipient).await?,
                LinkFrame::Data(DataFrame::Welcome { .. })
            ));
            let mut held: Option<fleet_runtime::HeldPause> = None;
            check_send_end_order(
                order,
                RaceSessionSocket {
                    socket: &mut sender,
                    address: SessionRef {
                        machine_id: INSTALLATION.parse()?,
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
                &fixture.organization_id,
                runtime.now()?,
                async |statement| runtime.statement_host().read(statement).await,
                async |phase| {
                    match phase {
                        RaceFence::Arm => held = Some(runtime.pause_points().hold_central(point)),
                        RaceFence::Wait => {
                            held.as_mut()
                                .ok_or("unarmed race fixture")?
                                .until_held()
                                .await
                        }
                        RaceFence::Release => held.take().ok_or("unarmed race fixture")?.release(),
                    }
                    Ok(())
                },
            )
            .await?;

            Ok(())
        }
        .await;
        fixture.close().await?;
        observed.map_err(|err| -> Box<dyn std::error::Error + Send + Sync> {
            format!("{suffix}: {err}").into()
        })?;
    }
    Ok(())
}
